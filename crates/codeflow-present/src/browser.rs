use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use std::{
    thread,
    time::{Duration, Instant},
};

#[cfg(any(windows, test))]
use std::collections::BTreeSet;

#[cfg(all(unix, not(target_os = "macos")))]
use std::os::unix::fs::OpenOptionsExt as _;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    error::PresentError,
    state::{
        create_private_dir_all, parse_launch_recovery_name, write_json_atomic, SessionStore,
        LAUNCH_RECOVERY_PREFIX,
    },
    Result,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct LaunchRecoveryRecord {
    schema_version: u32,
    session_id: Uuid,
    instance_id: Uuid,
    pid: Option<u32>,
    profile_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessIdentity {
    Owned,
    Absent,
    Reused,
}

/// Launch the one currently qualified native route without touching the
/// operator's browser profile or active window.
pub fn launch_isolated(
    store: &SessionStore,
    session_id: Uuid,
    bootstrap_path: &Path,
    profile_dir: &Path,
) -> Result<()> {
    verify_runtime_descendant(store.runtime_root(), bootstrap_path)?;
    let app_url = file_url(bootstrap_path)?;
    launch_url(store, session_id, &app_url, profile_dir)
}

/// The `file:` link to an owner-private bootstrap page, for an operator to
/// open when `codeflow` does not launch the browser itself (for example from an
/// agent sandbox). The page is single-use and expires with the bootstrap TTL.
pub fn handoff_link(store: &SessionStore, bootstrap_path: &Path) -> Result<String> {
    verify_runtime_descendant(store.runtime_root(), bootstrap_path)?;
    file_url(bootstrap_path)
}

pub fn launch_application(
    store: &SessionStore,
    session_id: Uuid,
    authority: &str,
    profile_dir: &Path,
) -> Result<()> {
    if !authority.starts_with("127.0.0.1:")
        || !authority
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b':'))
    {
        return Err(PresentError::BrowserUnavailable(
            "stored presentation authority is invalid".to_string(),
        ));
    }
    launch_url(
        store,
        session_id,
        &format!("http://{authority}/app/"),
        profile_dir,
    )
}

/// How long the second launch a window opening makes may take to hand its
/// window to the running browser and exit.
const WINDOW_HANDOFF_SECONDS: u64 = 10;

/// Open a new review window in the session's running isolated browser, as
/// `present show` does once every window was closed and the browser is still
/// within its grace. A second launch on the same profile hands its window to
/// the running browser and exits, so the recorded browser process stays the
/// same. Returns `false`, opening nothing, when the recorded browser is no
/// longer running; the caller then launches a new one.
pub fn open_window(
    store: &SessionStore,
    session_id: Uuid,
    bootstrap_path: &Path,
    profile_dir: &Path,
) -> Result<bool> {
    verify_runtime_descendant(store.runtime_root(), bootstrap_path)?;
    verify_profile_path(store.runtime_root(), profile_dir)?;
    let _launch_lease = store.acquire_browser_launch_lease(session_id)?;
    let session = store.load(session_id)?;
    let (Some(pid), Some(instance_id)) = (session.browser_pid, session.browser_instance) else {
        return Ok(false);
    };
    if process_identity(pid, instance_id, profile_dir)? != ProcessIdentity::Owned {
        return Ok(false);
    }
    // A debug build under the headless lifecycle check: headless Chrome
    // takes no second launch, so the window opens over the debugging port
    // instead. The headed check and a release build take the second launch.
    #[cfg(debug_assertions)]
    if let Some(port) = test_debugging_port().filter(|_| !test_headed()) {
        return open_test_window(port, &file_url(bootstrap_path)?).map(|()| true);
    }
    let executable = qualified_browser()?;
    let handoff_instance = Uuid::new_v4();
    let mut command = configured_browser_launch_command(
        &executable,
        &file_url(bootstrap_path)?,
        profile_dir,
        handoff_instance,
    );
    let mut child = command
        .spawn()
        .map_err(|error| PresentError::io(&executable, error))?;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(WINDOW_HANDOFF_SECONDS);
    loop {
        if child
            .try_wait()
            .map_err(|error| PresentError::io(&executable, error))?
            .map(handoff_outcome)
            .transpose()?
            .is_some()
        {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            // The handoff never reached the running browser: this launch
            // became a browser of its own, which nothing records, so it goes.
            let cleanup = terminate_qualified_process(child.id(), handoff_instance, profile_dir);
            let _ = child.wait();
            return Err(PresentError::BrowserUnavailable(format!(
                "the running isolated browser did not take the new window within {WINDOW_HANDOFF_SECONDS} s{}",
                cleanup.err().map_or_else(String::new, |error| format!("; cleanup: {error}"))
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A second launch that handed its window over exits 0; any other exit
/// opened nothing, so `show` says so instead of reporting a window.
fn handoff_outcome(status: std::process::ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(PresentError::BrowserUnavailable(format!(
            "the second browser launch exited with {status} without opening a window"
        )))
    }
}

/// Opens a page in the headless test browser through its debugging port.
#[cfg(debug_assertions)]
fn open_test_window(port: u16, url: &str) -> Result<()> {
    use std::io::{Read as _, Write as _};
    let unavailable = |error: std::io::Error| PresentError::BrowserUnavailable(error.to_string());
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(unavailable)?;
    write!(
        stream,
        "PUT /json/new?{url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    )
    .map_err(unavailable)?;
    // The debugging server may hold the connection open: the status line
    // is all this needs.
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .map_err(unavailable)?;
    let mut buffer = [0_u8; 512];
    let read = stream.read(&mut buffer).map_err(unavailable)?;
    if buffer[..read].starts_with(b"HTTP/1.1 200") {
        Ok(())
    } else {
        Err(PresentError::BrowserUnavailable(
            "the test browser refused a new window".to_string(),
        ))
    }
}

fn launch_url(
    store: &SessionStore,
    session_id: Uuid,
    app_url: &str,
    profile_dir: &Path,
) -> Result<()> {
    verify_profile_path(store.runtime_root(), profile_dir)?;
    let _launch_lease = store.acquire_browser_launch_lease(session_id)?;
    recover_launch_records_locked(store, session_id, profile_dir)?;
    if store.load(session_id)?.browser_instance.is_some() {
        return Err(PresentError::BrowserAlreadyOpen(session_id.to_string()));
    }
    create_private_dir_all(profile_dir)?;
    let executable = qualified_browser()?;

    let instance_id = Uuid::new_v4();
    let recovery_path = launch_recovery_path(profile_dir, instance_id)?;
    if recovery_path
        .try_exists()
        .map_err(|error| PresentError::io(&recovery_path, error))?
    {
        return Err(PresentError::CorruptState(format!(
            "browser launch recovery record already exists at {}",
            recovery_path.display()
        )));
    }
    write_launch_recovery(
        store,
        session_id,
        &recovery_path,
        instance_id,
        None,
        profile_dir,
    )?;
    let mut command =
        configured_browser_launch_command(&executable, app_url, profile_dir, instance_id);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = remove_launch_recovery(store, session_id, &recovery_path);
            return Err(PresentError::io(executable, error));
        }
    };
    if let Err(error) = write_launch_recovery(
        store,
        session_id,
        &recovery_path,
        instance_id,
        Some(child.id()),
        profile_dir,
    ) {
        return match terminate_qualified_process(child.id(), instance_id, profile_dir) {
            Ok(()) => {
                let _ = child.wait();
                let _ = remove_launch_recovery(store, session_id, &recovery_path);
                Err(error)
            }
            Err(cleanup) => Err(PresentError::BrowserUnavailable(format!(
                "browser launch recovery could not record pid {}: {error}; rollback was not proven: {cleanup}. Marker-bound recovery evidence remains at {}",
                child.id(),
                recovery_path.display()
            ))),
        };
    }
    if let Err(error) = store.set_browser(session_id, child.id(), instance_id) {
        match terminate_qualified_process(child.id(), instance_id, profile_dir) {
            Ok(()) => {
                let _ = child.wait();
                if profile_dir.exists() {
                    fs::remove_dir_all(profile_dir)
                        .map_err(|cleanup| PresentError::io(profile_dir, cleanup))?;
                }
                remove_launch_recovery(store, session_id, &recovery_path)?;
            }
            Err(cleanup) => {
                return Err(PresentError::BrowserUnavailable(format!(
                    "browser registration failed: {error}; launch rollback could not prove cleanup for pid {}, instance {instance_id}, profile {}: {cleanup}. Recovery evidence was retained at {}",
                    child.id(),
                    profile_dir.display(),
                    recovery_path.display()
                )));
            }
        }
        return Err(error);
    }
    remove_launch_recovery(store, session_id, &recovery_path)?;
    Ok(())
}

fn launch_recovery_path(profile_dir: &Path, instance_id: Uuid) -> Result<PathBuf> {
    let session = profile_dir
        .parent()
        .ok_or_else(|| PresentError::UnsafePath(profile_dir.to_path_buf()))?;
    let control = session.join("control");
    create_private_dir_all(&control)?;
    Ok(control.join(format!(
        "{LAUNCH_RECOVERY_PREFIX}{}.json",
        instance_id.simple()
    )))
}

fn write_launch_recovery(
    store: &SessionStore,
    session_id: Uuid,
    path: &Path,
    instance_id: Uuid,
    pid: Option<u32>,
    profile_dir: &Path,
) -> Result<()> {
    let record = LaunchRecoveryRecord {
        schema_version: 1,
        session_id,
        instance_id,
        pid,
        profile_dir: profile_dir.to_path_buf(),
    };
    let bytes = serde_json::to_vec_pretty(&record)?
        .len()
        .checked_add(1)
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or_else(|| PresentError::CorruptState("runtime recovery size overflow".to_string()))?;
    let _lease = store.prepare_runtime_control_mutation(session_id, bytes)?;
    write_json_atomic(path, &record)
}

fn remove_launch_recovery(store: &SessionStore, session_id: Uuid, path: &Path) -> Result<()> {
    let _lease = store.prepare_runtime_control_mutation(session_id, 0)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !crate::platform::is_link_like(&metadata) => {
            fs::remove_file(path).map_err(|error| PresentError::io(path, error))
        }
        Ok(_) => Err(PresentError::UnsafePath(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PresentError::io(path, error)),
    }
}

/// Reconcile any launch transaction that did not reach durable browser
/// registration. The session-scoped launch lease prevents a retry from
/// replacing the only evidence for an earlier attempt.
pub fn recover_incomplete_launch(
    store: &SessionStore,
    session_id: Uuid,
    profile_dir: &Path,
) -> Result<()> {
    verify_profile_path(store.runtime_root(), profile_dir)?;
    let _launch_lease = store.acquire_browser_launch_lease(session_id)?;
    recover_launch_records_locked(store, session_id, profile_dir)
}

fn recover_launch_records_locked(
    store: &SessionStore,
    session_id: Uuid,
    profile_dir: &Path,
) -> Result<()> {
    if let Some((path, record)) = launch_recovery_record(profile_dir, session_id)? {
        let session = store.load(session_id)?;
        if session.browser_instance == Some(record.instance_id)
            && session.browser_pid == record.pid
            && record.pid.is_some()
        {
            return remove_launch_recovery(store, session_id, &path);
        }

        terminate_recovery_record(&record)?;
        if record.profile_dir.exists() {
            fs::remove_dir_all(&record.profile_dir)
                .map_err(|error| PresentError::io(&record.profile_dir, error))?;
        }
        if session.browser_instance == Some(record.instance_id) {
            let _ = store.clear_browser(session_id, record.instance_id)?;
        }
        remove_launch_recovery(store, session_id, &path)?;
    }
    Ok(())
}

fn launch_recovery_record(
    profile_dir: &Path,
    session_id: Uuid,
) -> Result<Option<(PathBuf, LaunchRecoveryRecord)>> {
    let control = profile_dir
        .parent()
        .ok_or_else(|| PresentError::UnsafePath(profile_dir.to_path_buf()))?
        .join("control");
    let entries = match fs::read_dir(&control) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(PresentError::io(&control, error)),
    };
    let mut found = None;
    for entry in entries {
        let entry = entry.map_err(|error| PresentError::io(&control, error))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(instance_id) = parse_launch_recovery_name(&name, &entry.path())? else {
            continue;
        };
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| PresentError::io(entry.path(), error))?;
        if !metadata.is_file()
            || crate::platform::is_link_like(&metadata)
            || metadata.len() > crate::limits::MAX_RUNTIME_CONTROL_BYTES
        {
            return Err(PresentError::UnsafePath(entry.path()));
        }
        let bytes =
            fs::read(entry.path()).map_err(|error| PresentError::io(entry.path(), error))?;
        let record: LaunchRecoveryRecord = serde_json::from_slice(&bytes)?;
        if record.schema_version != 1
            || record.session_id != session_id
            || record.instance_id != instance_id
            || record.profile_dir != profile_dir
        {
            return Err(PresentError::CorruptState(format!(
                "browser launch recovery record {} does not match its session, name, or profile",
                entry.path().display()
            )));
        }
        if found.replace((entry.path(), record)).is_some() {
            return Err(PresentError::CorruptState(
                "multiple browser launch recovery records exist for one serialized session"
                    .to_string(),
            ));
        }
    }
    Ok(found)
}

fn terminate_recovery_record(record: &LaunchRecoveryRecord) -> Result<()> {
    let mut candidates = owned_process_candidates(record.instance_id, &record.profile_dir)?;
    if let Some(pid) = record.pid {
        match process_identity(pid, record.instance_id, &record.profile_dir)? {
            ProcessIdentity::Owned if !candidates.contains(&pid) => candidates.push(pid),
            ProcessIdentity::Owned | ProcessIdentity::Absent | ProcessIdentity::Reused => {}
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    for pid in candidates {
        terminate_qualified_process(pid, record.instance_id, &record.profile_dir)?;
    }
    if !owned_process_candidates(record.instance_id, &record.profile_dir)?.is_empty()
        || !profile_resources_released(&record.profile_dir)?
    {
        return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
            "the exact launch attempt still owns a process or profile resource",
        )));
    }
    Ok(())
}

/// Read by debug builds only; see `configured_browser_launch_command`.
#[cfg(debug_assertions)]
const TEST_DEBUGGING_PORT_ENV: &str = "CF_PRESENT_TEST_DEBUGGING_PORT";

/// Read by debug builds only: with the debugging port, runs the browser
/// headed so the check proves the production second launch.
#[cfg(debug_assertions)]
const TEST_HEADED_ENV: &str = "CF_PRESENT_TEST_HEADED";

/// Whether the lifecycle check asked for a headed browser.
#[cfg(debug_assertions)]
fn test_headed() -> bool {
    std::env::var_os(TEST_HEADED_ENV).is_some()
}

/// The lifecycle check's debugging port, when it set one.
#[cfg(debug_assertions)]
fn test_debugging_port() -> Option<u16> {
    std::env::var_os(TEST_DEBUGGING_PORT_ENV)?
        .to_str()?
        .parse::<u16>()
        .ok()
}

fn browser_launch_command(executable: &Path) -> Command {
    crate::platform::restricted_command(executable)
}

fn configured_browser_launch_command(
    executable: &Path,
    app_url: &str,
    profile_dir: &Path,
    instance_id: Uuid,
) -> Command {
    let mut command = browser_launch_command(executable);
    command
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--cf-present-instance={instance_id}"))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--disable-extensions")
        // Never touch the operator's keychain: a profile under another HOME
        // made macOS offer to reset the login keychain (TSK-441).
        .arg("--use-mock-keychain")
        .arg("--password-store=basic")
        .arg("--disk-cache-size=33554432")
        .arg("--media-cache-size=8388608")
        .arg(format!("--app={app_url}"));
    // A debug build only: the real-browser lifecycle check drives the browser
    // codeflow launched over a loopback debugging port, headless so a test run
    // never opens a window on the host. A release build never reads the
    // variable.
    #[cfg(debug_assertions)]
    if let Some(port) = test_debugging_port() {
        if !test_headed() {
            command.arg("--headless=new");
        }
        command.arg(format!("--remote-debugging-port={port}"));
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command
}

pub fn is_isolated_running(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<bool> {
    match process_identity(pid, instance_id, profile_dir)? {
        ProcessIdentity::Owned => Ok(true),
        ProcessIdentity::Absent | ProcessIdentity::Reused => {
            if owned_process_candidates(instance_id, profile_dir)?.is_empty()
                && profile_resources_released(profile_dir)?
            {
                Ok(false)
            } else {
                Err(PresentError::BrowserUnavailable(orphan_recovery_message(
                    "the recorded browser PID is absent or reused, but exact owned resources remain",
                )))
            }
        }
    }
}

pub fn terminate_isolated(
    store: &SessionStore,
    session_id: Uuid,
    pid: u32,
    instance_id: Uuid,
    profile_dir: &Path,
) -> Result<()> {
    verify_profile_path(store.runtime_root(), profile_dir)?;
    let _launch_lease = store.acquire_browser_launch_lease(session_id)?;
    terminate_isolated_locked(store, session_id, pid, instance_id, profile_dir)
}

fn terminate_isolated_locked(
    store: &SessionStore,
    session_id: Uuid,
    pid: u32,
    instance_id: Uuid,
    profile_dir: &Path,
) -> Result<()> {
    if profile_dir.file_name().and_then(|name| name.to_str()) != Some("browser-profile") {
        return Err(PresentError::UnsafePath(profile_dir.to_path_buf()));
    }
    terminate_qualified_process(pid, instance_id, profile_dir)?;
    if profile_dir.exists() {
        fs::remove_dir_all(profile_dir).map_err(|error| PresentError::io(profile_dir, error))?;
    }
    let _ = store.clear_browser(session_id, instance_id)?;
    Ok(())
}

fn verify_runtime_descendant(root: &Path, path: &Path) -> Result<()> {
    verify_owned_child(root, path)
}

fn verify_profile_path(root: &Path, profile_dir: &Path) -> Result<()> {
    if profile_dir.file_name().and_then(|name| name.to_str()) != Some("browser-profile") {
        return Err(PresentError::UnsafePath(profile_dir.to_path_buf()));
    }
    let parent = profile_dir
        .parent()
        .ok_or_else(|| PresentError::UnsafePath(profile_dir.to_path_buf()))?;
    verify_owned_child(root, parent)?;
    if profile_dir.exists() {
        verify_owned_child(root, profile_dir)?;
    }
    Ok(())
}

/// How the cleanup learned that a browser's process group had ended.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum GroupEnd {
    /// It saw that no member runs any more.
    Seen,
    /// It spent the whole grace first, and the browser was gone after that.
    GraceSpent,
    /// It had to send SIGKILL after the grace.
    Forced,
}

/// The time a browser's process group has to end by itself after SIGTERM.
#[cfg(unix)]
const GRACEFUL_END: Duration = Duration::from_secs(3);

#[cfg(unix)]
fn terminate_qualified_process(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<()> {
    end_qualified_group(pid, instance_id, profile_dir).map(drop)
}

#[cfg(unix)]
fn end_qualified_group(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<GroupEnd> {
    match process_identity(pid, instance_id, profile_dir)? {
        ProcessIdentity::Owned => {}
        ProcessIdentity::Absent | ProcessIdentity::Reused => {
            if owned_process_candidates(instance_id, profile_dir)?.is_empty()
                && profile_resources_released(profile_dir)?
            {
                return Ok(GroupEnd::Seen);
            }
            return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
                "the recorded browser PID is absent or reused, but exact owned resources remain",
            )));
        }
    }
    let pid = i32::try_from(pid).map_err(|_| {
        PresentError::BrowserUnavailable("browser PID is outside the platform range".to_string())
    })?;
    if unsafe { libc::kill(-pid, libc::SIGTERM) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(PresentError::io(
                "browser process group graceful signal",
                error,
            ));
        }
        return Ok(GroupEnd::Seen);
    }
    let deadline = Instant::now() + GRACEFUL_END;
    while Instant::now() < deadline {
        if unsafe { libc::kill(-pid, 0) } != 0 || process_group_holds_only_exited_members(pid)? {
            return Ok(GroupEnd::Seen);
        }
        thread::sleep(Duration::from_millis(50));
    }
    let raw_pid = u32::try_from(pid).map_err(|_| {
        PresentError::BrowserUnavailable("browser PID is outside the platform range".to_string())
    })?;
    if process_identity(raw_pid, instance_id, profile_dir)? != ProcessIdentity::Owned {
        if owned_process_candidates(instance_id, profile_dir)?.is_empty() {
            return Ok(GroupEnd::GraceSpent);
        }
        return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
            "browser ownership changed before forced escalation",
        )));
    }
    if unsafe { libc::kill(-pid, libc::SIGKILL) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(PresentError::io(
                "browser process group forced signal",
                error,
            ));
        }
        return Ok(GroupEnd::GraceSpent);
    }
    let kill_deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < kill_deadline {
        if process_group_is_absent(pid)? || process_group_holds_only_exited_members(pid)? {
            return Ok(GroupEnd::Forced);
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(PresentError::BrowserUnavailable(
        "the reverified owned presentation browser process group did not exit after SIGKILL"
            .to_string(),
    ))
}

#[cfg(target_os = "macos")]
fn process_identity(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<ProcessIdentity> {
    let output = macos_identity_command(pid)
        .output()
        .map_err(|error| PresentError::io("/bin/ps", error))?;
    let pid_i32 = i32::try_from(pid).map_err(|_| {
        PresentError::BrowserUnavailable("browser PID is outside the platform range".to_string())
    })?;
    if !output.status.success() || output.stdout.is_empty() {
        if !leaderless_group_exits(|| process_group_is_absent(pid_i32))? {
            return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
                "browser process group exists without its verifiable leader",
            )));
        }
        return Ok(ProcessIdentity::Absent);
    }
    if output.stdout.len() > 64 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "browser identity output exceeded its bound".to_string(),
        ));
    }
    Ok(rendered_process_identity(
        &output.stdout,
        instance_id,
        profile_dir,
    ))
}

/// Judges the `ps` rendering of one process: owned when it shows both
/// identity arguments, reused otherwise.
///
/// OS text rule (issue 79, `docs/architecture.md`): the rendering is compared
/// as bytes and never decoded. Identity is an exact match of two arguments, so
/// a byte that is not valid UTF-8 elsewhere in the line cannot change the
/// answer and must not refuse the read, and an invalid byte can never equal a
/// valid character such as U+FFFD in the profile path, which a lossy decode
/// would let it do. Refusing the read for its encoding would fail `present
/// close` on a machine with an unusual process name.
#[cfg(any(target_os = "macos", test))]
fn rendered_process_identity(
    stdout: &[u8],
    instance_id: Uuid,
    profile_dir: &Path,
) -> ProcessIdentity {
    let profile = format!("--user-data-dir={}", profile_dir.display());
    let instance = format!("--cf-present-instance={instance_id}");
    if rendered_command_line_contains_argument(stdout, &profile)
        && rendered_command_line_contains_argument(stdout, &instance)
    {
        ProcessIdentity::Owned
    } else {
        ProcessIdentity::Reused
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_identity_command(pid: u32) -> Command {
    let mut command = crate::platform::restricted_command("/bin/ps");
    command.args(["-p", &pid.to_string(), "-o", "command="]);
    command
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_identity(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<ProcessIdentity> {
    process_identity_from_proc(Path::new("/proc"), pid, instance_id, profile_dir)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_identity_from_proc(
    proc_root: &Path,
    pid: u32,
    instance_id: Uuid,
    profile_dir: &Path,
) -> Result<ProcessIdentity> {
    // The leader is gone: its group must finish exiting too, or the check
    // refuses the members it cannot prove.
    let leader_gone = || {
        let pid = i32::try_from(pid).map_err(|_| {
            PresentError::BrowserUnavailable(
                "browser PID is outside the platform range".to_string(),
            )
        })?;
        if !leaderless_group_exits(|| {
            Ok(process_group_is_absent(pid)?
                || linux_group_holds_only_exited_members(proc_root, pid)?)
        })? {
            return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
                "browser process group exists without its verifiable leader",
            )));
        }
        Ok(ProcessIdentity::Absent)
    };
    let command_path = proc_root.join(pid.to_string()).join("cmdline");
    let metadata = match fs::symlink_metadata(&command_path) {
        Ok(metadata) => metadata,
        Err(error) if proc_entry_exited(&error) => return leader_gone(),
        Err(error) => return Err(PresentError::io(command_path, error)),
    };
    if !metadata.is_file() || metadata.len() > 64 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "browser identity output exceeded its bound".to_string(),
        ));
    }
    // The leader can exit between any two of these reads; a read that finds
    // it gone takes the same path as an entry that was already gone.
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&command_path)
    {
        Ok(file) => file,
        Err(error) if proc_entry_exited(&error) => return leader_gone(),
        Err(error) => return Err(PresentError::io(&command_path, error)),
    };
    let mut bytes = Vec::with_capacity(
        usize::try_from(metadata.len()).expect("64-KiB process command bound fits usize"),
    );
    let mut bounded = std::io::Read::take(file, 64 * 1024 + 1);
    match std::io::Read::read_to_end(&mut bounded, &mut bytes) {
        Ok(_) => {}
        Err(error) if proc_entry_exited(&error) => return leader_gone(),
        Err(error) => return Err(PresentError::io(&command_path, error)),
    }
    if bytes.len() > 64 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "browser identity output exceeded its bound".to_string(),
        ));
    }
    let arguments = linux_command_line_arguments(&bytes);
    if !arguments_prove_identity(&arguments, instance_id, profile_dir) {
        return Ok(ProcessIdentity::Reused);
    }
    Ok(ProcessIdentity::Owned)
}

#[cfg(unix)]
fn process_group_is_absent(pid: i32) -> Result<bool> {
    if unsafe { libc::kill(-pid, 0) } == 0 {
        return Ok(false);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(true)
    } else if error.raw_os_error() == Some(libc::EPERM) {
        Ok(false)
    } else {
        Err(PresentError::io("browser process group probe", error))
    }
}

/// How long a process group whose recorded leader is gone may take to
/// finish exiting. A closed browser's helper processes exit after its main
/// process, so the group can outlive the leader by a moment.
#[cfg(unix)]
const LEADERLESS_GROUP_EXIT_WAIT: Duration = Duration::from_secs(2);

/// Whether a process group whose leader is gone finishes exiting within
/// [`LEADERLESS_GROUP_EXIT_WAIT`], polling `has_exited`. A group that still
/// holds a live member after the wait, or one that cannot be read, has not
/// exited, and the caller refuses it.
#[cfg(unix)]
fn leaderless_group_exits(mut has_exited: impl FnMut() -> Result<bool>) -> Result<bool> {
    let deadline = Instant::now() + LEADERLESS_GROUP_EXIT_WAIT;
    loop {
        if has_exited()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Whether every remaining member of process group `pgid` has exited and only
/// waits to be reaped. Only Linux can tell, from `/proc`; elsewhere a member
/// that answers a signal probe counts as running.
#[cfg(unix)]
#[cfg_attr(target_os = "macos", allow(clippy::unnecessary_wraps))]
fn process_group_holds_only_exited_members(pgid: i32) -> Result<bool> {
    #[cfg(not(target_os = "macos"))]
    {
        linux_group_holds_only_exited_members(Path::new("/proc"), pgid)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = pgid;
        Ok(false)
    }
}

/// The most `/proc` process entries one scan reads: Linux's `PID_MAX_LIMIT`
/// on 64-bit systems, the most process ids the kernel can hand out. Each
/// entry is read in bounded memory, so this only ends a scan of a `/proc`
/// that no real host can show; a fixed lower count would refuse a busy host.
#[cfg(all(unix, not(target_os = "macos")))]
const PROC_ENTRY_BOUND: usize = 4_194_304;

/// Whether `/proc` shows at least one member of process group `pgid` and
/// every member it shows has exited: state `Z` (exited, not yet reaped) or
/// `X` (being removed). An exited process runs nothing and is never
/// signalled. Any member still running, or any process whose state cannot be
/// read, means the group has not been shown to have exited.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_group_holds_only_exited_members(proc_root: &Path, pgid: i32) -> Result<bool> {
    let mut examined = 0_usize;
    let mut exited_members = 0_usize;
    for entry in fs::read_dir(proc_root).map_err(|error| PresentError::io(proc_root, error))? {
        let entry = entry.map_err(|error| PresentError::io(proc_root, error))?;
        if entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
            .is_none()
        {
            continue;
        }
        examined += 1;
        if examined > PROC_ENTRY_BOUND {
            return Ok(false);
        }
        let mut stat = Vec::new();
        let read = fs::File::open(entry.path().join("stat")).and_then(|file| {
            std::io::Read::read_to_end(&mut std::io::Read::take(file, 4096 + 1), &mut stat)
        });
        match read {
            Ok(_) => {}
            Err(error) if proc_entry_exited(&error) => continue,
            Err(_) => return Ok(false),
        }
        if stat.len() > 4096 {
            return Ok(false);
        }
        let Some((group, state)) = linux_stat_group_and_state(&stat) else {
            return Ok(false);
        };
        if group != pgid {
            continue;
        }
        if !matches!(state, b'Z' | b'X') {
            return Ok(false);
        }
        exited_members += 1;
    }
    Ok(exited_members > 0)
}

/// Whether a `/proc/<pid>` read failed because the process is gone: its entry
/// no longer exists (`ENOENT`), or it was reaped while the file was open
/// (`ESRCH`). Any other failure, such as a permission error, proves nothing
/// about the process and stays an error.
#[cfg(all(unix, not(target_os = "macos")))]
fn proc_entry_exited(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// The process group and state letter in one `/proc/<pid>/stat` line. The
/// command name in parentheses may hold spaces and parentheses, so the
/// fields are read after its last closing parenthesis.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn linux_stat_group_and_state(stat: &[u8]) -> Option<(i32, u8)> {
    let close = stat.iter().rposition(|byte| *byte == b')')?;
    let rest = std::str::from_utf8(stat.get(close + 1..)?).ok()?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?;
    let _parent = fields.next()?;
    let group = fields.next()?.parse().ok()?;
    match state.as_bytes() {
        [letter] => Some((group, *letter)),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn owned_process_candidates(instance_id: Uuid, profile_dir: &Path) -> Result<Vec<u32>> {
    let mut command = crate::platform::restricted_command("/bin/ps");
    command
        .args(["-axww", "-o", "pid=", "-o", "command="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|error| PresentError::io("/bin/ps", error))?;
    let stdout = child
        .stdout
        .take()
        .expect("the process listing's stdout is piped");
    // The listing is read as it streams, one bounded line at a time, so its
    // total size never matters: a busy host lists far more than any fixed
    // total cap would allow.
    let scanned =
        macos_inventory_candidates(std::io::BufReader::new(stdout), instance_id, profile_dir);
    if scanned.is_err() {
        // The listing was not read to its end; stop `ps` so it is reaped.
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| PresentError::io("/bin/ps", error))?;
    let candidates = scanned?;
    if !status.success() {
        return Err(PresentError::BrowserUnavailable(
            "browser process inventory failed".to_string(),
        ));
    }
    Ok(candidates)
}

/// The owned browser processes in a `ps -axww -o pid= -o command=` listing,
/// read line by line in bounded memory.
#[cfg(any(target_os = "macos", test))]
// An unreadable candidate PID is unproven: owned_process_candidates propagates
// BrowserUnavailable, so browser ownership cannot be certified.
fn macos_inventory_candidates(
    mut listing: impl std::io::BufRead,
    instance_id: Uuid,
    profile_dir: &Path,
) -> Result<Vec<u32>> {
    // `ps` lists every user's processes, and one caught in the middle of
    // `exec` can show bytes that are not UTF-8 (seen under a loaded full
    // gate, TSK-142 AC-6). Refusing the whole listing for it would fail
    // cleanup on any busy machine. The listing is compared as bytes (issue
    // 79), so an owned line is still found and no other line can come to
    // match, whatever bytes it holds.
    let profile = format!("--user-data-dir={}", profile_dir.display());
    let instance = format!("--cf-present-instance={instance_id}");
    let mut candidates = Vec::new();
    let mut line = Vec::new();
    loop {
        let read = read_inventory_line(&mut listing, &mut line, instance.as_bytes())
            .map_err(|error| PresentError::io("/bin/ps", error))?;
        match read {
            InventoryLine::End => break,
            // Every owned line holds the instance argument, a random UUID
            // this session chose, so a line too long to keep that does not
            // hold it is not ours. One that holds it cannot be read whole,
            // so it is refused, never taken for unrelated.
            InventoryLine::Overlong { holds_instance } => {
                if holds_instance {
                    return Err(PresentError::BrowserUnavailable(
                        "browser process identity exceeded its bound".to_string(),
                    ));
                }
                continue;
            }
            InventoryLine::Whole => {}
        }
        let line = line.trim_ascii_start();
        let Some(split) = line.iter().position(u8::is_ascii_whitespace) else {
            continue;
        };
        let (pid, command) = line.split_at(split);
        let command = command.trim_ascii_start();
        if rendered_command_line_contains_argument(command, &profile)
            && rendered_command_line_contains_argument(command, &instance)
        {
            candidates.push(
                std::str::from_utf8(pid)
                    .ok()
                    .and_then(|pid| pid.parse::<u32>().ok())
                    .ok_or_else(|| {
                        PresentError::BrowserUnavailable(
                            "browser process inventory contained an invalid PID".to_string(),
                        )
                    })?,
            );
            if candidates.len() > 64 {
                return Err(PresentError::BrowserUnavailable(
                    "browser process candidate count exceeded its bound".to_string(),
                ));
            }
        }
    }
    Ok(candidates)
}

/// One line of a process listing, as [`read_inventory_line`] read it.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum InventoryLine {
    /// The listing has no more lines.
    End,
    /// The line, without its newline, is in the buffer.
    Whole,
    /// The line is longer than [`PROCESS_COMMAND_LINE_BOUND`]. It was read
    /// to its end without being kept; the buffer holds nothing of it.
    Overlong {
        /// Somewhere in the line the needle appeared, byte for byte.
        holds_instance: bool,
    },
}

/// Reads the next line of `listing` into `line`, keeping at most
/// [`PROCESS_COMMAND_LINE_BOUND`] bytes of it. A longer line is consumed to its
/// end in bounded memory, and only whether it held `needle` is kept.
#[cfg(any(target_os = "macos", test))]
fn read_inventory_line(
    listing: &mut impl std::io::BufRead,
    line: &mut Vec<u8>,
    needle: &[u8],
) -> std::io::Result<InventoryLine> {
    line.clear();
    let mut read_any = false;
    let mut overlong = false;
    let mut holds_needle = false;
    // While a line is overlong: the last bytes of it that could still begin
    // the needle, followed by the bytes just read.
    let mut window = Vec::new();
    let keep = needle.len().saturating_sub(1);
    loop {
        let buffer = match listing.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if buffer.is_empty() {
            break;
        }
        read_any = true;
        let end = buffer.iter().position(|byte| *byte == b'\n');
        let chunk = &buffer[..end.unwrap_or(buffer.len())];
        if !overlong && line.len() + chunk.len() > PROCESS_COMMAND_LINE_BOUND {
            overlong = true;
            window = std::mem::take(line);
        }
        if overlong {
            window.extend_from_slice(chunk);
            holds_needle |= !needle.is_empty()
                && window
                    .windows(needle.len())
                    .any(|candidate| candidate == needle);
            let drop = window.len().saturating_sub(keep);
            window.drain(..drop);
        } else {
            line.extend_from_slice(chunk);
        }
        let consumed = end.map_or(buffer.len(), |end| end + 1);
        listing.consume(consumed);
        if end.is_some() {
            break;
        }
    }
    Ok(if !read_any {
        InventoryLine::End
    } else if overlong {
        InventoryLine::Overlong {
            holds_instance: holds_needle,
        }
    } else {
        InventoryLine::Whole
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn owned_process_candidates(instance_id: Uuid, profile_dir: &Path) -> Result<Vec<u32>> {
    let current_uid = unsafe { libc::geteuid() };
    owned_process_candidates_from_proc(Path::new("/proc"), current_uid, instance_id, profile_dir)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn owned_process_candidates_from_proc(
    proc_root: &Path,
    current_uid: u32,
    instance_id: Uuid,
    profile_dir: &Path,
) -> Result<Vec<u32>> {
    use std::os::unix::fs::MetadataExt as _;

    let mut candidates = Vec::new();
    let mut examined = 0_usize;
    for entry in fs::read_dir(proc_root).map_err(|error| PresentError::io(proc_root, error))? {
        let entry = entry.map_err(|error| PresentError::io(proc_root, error))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        examined += 1;
        if examined > PROC_ENTRY_BOUND {
            return Err(PresentError::BrowserUnavailable(
                "browser process inventory exceeded its bound".to_string(),
            ));
        }
        let process_dir = entry.path();
        let metadata = match fs::metadata(&process_dir) {
            Ok(metadata) => metadata,
            Err(error) if proc_entry_exited(&error) => continue,
            Err(error) => return Err(PresentError::io(&process_dir, error)),
        };
        if metadata.uid() != current_uid {
            continue;
        }
        let cmdline = process_dir.join("cmdline");
        // Any other process of this user can have a command line that is not
        // UTF-8 or is over the bound. It is not ours unless one of its
        // arguments is exactly each identity argument, which a pass over its
        // raw bytes decides at any length in bounded memory, whatever bytes
        // the rest holds (issue 79). A process without both is skipped; one
        // that carries both keeps the length bound below, and a command line
        // too long to inspect is refused, never taken for unrelated.
        let file = match fs::File::open(&cmdline) {
            Ok(file) => file,
            Err(error) if proc_entry_exited(&error) => continue,
            Err(error) => return Err(PresentError::io(&cmdline, error)),
        };
        let scan_limit = PROCESS_COMMAND_LINE_SCAN_BOUND
            .checked_add(1)
            .expect("process command scan bound leaves room for one more byte");
        let scan = match scan_command_line(
            std::io::Read::take(file, scan_limit),
            instance_id,
            profile_dir,
        ) {
            Ok(scan) => scan,
            Err(error) if proc_entry_exited(&error) => continue,
            Err(error) => return Err(PresentError::io(&cmdline, error)),
        };
        if scan.length > PROCESS_COMMAND_LINE_SCAN_BOUND {
            return Err(PresentError::BrowserUnavailable(
                "browser process identity exceeded its bound".to_string(),
            ));
        }
        if !scan.carries_identity {
            continue;
        }
        if scan.length > u64::try_from(PROCESS_COMMAND_LINE_BOUND).expect("64-KiB bound fits u64") {
            return Err(PresentError::BrowserUnavailable(
                "browser process identity exceeded its bound".to_string(),
            ));
        }
        let arguments = linux_command_line_arguments(&scan.head);
        if arguments_prove_identity(&arguments, instance_id, profile_dir) {
            candidates.push(pid);
            if candidates.len() > 64 {
                return Err(PresentError::BrowserUnavailable(
                    "browser process candidate count exceeded its bound".to_string(),
                ));
            }
        }
    }
    Ok(candidates)
}

/// The longest command line that is parsed into arguments for one process of
/// the inventory, and on macOS the longest listing line kept.
#[cfg(any(unix, test))]
const PROCESS_COMMAND_LINE_BOUND: usize = 64 * 1024;

/// The most bytes inspected of one command line. The kernel limits the
/// arguments and environment of a new process to 6 MiB, so a longer one is
/// not a process this scan can have met by launching it.
#[cfg(all(unix, not(target_os = "macos")))]
const PROCESS_COMMAND_LINE_SCAN_BOUND: u64 = 8 * 1024 * 1024;

/// What one pass over the raw bytes of a command line found.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
struct CommandLineScan {
    /// The first bytes, at most the parse bound plus one.
    head: Vec<u8>,
    /// How many bytes were inspected, at most the scan bound plus one.
    length: u64,
    /// The command line has an argument equal to the profile argument and one
    /// equal to the instance argument, whatever its other bytes are.
    carries_identity: bool,
}

/// Reads a command line once, in bounded memory, and reports whether its
/// NUL-separated arguments hold both identity arguments byte for byte. No
/// UTF-8 or length limit applies to the search: a process whose arguments are
/// not valid text, or are far over the parse bound, still shows whether it
/// carries them, so only a process that does is held to the length bound.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn scan_command_line(
    mut reader: impl std::io::Read,
    instance_id: Uuid,
    profile_dir: &Path,
) -> std::io::Result<CommandLineScan> {
    let profile = format!("--user-data-dir={}", profile_dir.display()).into_bytes();
    let instance = format!("--cf-present-instance={instance_id}").into_bytes();
    let longest = profile.len().max(instance.len());
    let head_limit = PROCESS_COMMAND_LINE_BOUND + 1;
    let mut scan = CommandLineScan {
        head: Vec::new(),
        length: 0,
        carries_identity: false,
    };
    let (mut has_profile, mut has_instance) = (false, false);
    // The argument being read, kept only while it can still equal an
    // identity argument.
    let mut argument = Vec::new();
    let mut overlong = false;
    let mut buffer = [0_u8; 8192];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let chunk = &buffer[..read];
        scan.length += u64::try_from(read).expect("a read length fits u64");
        let room = head_limit.saturating_sub(scan.head.len()).min(read);
        scan.head.extend_from_slice(&chunk[..room]);
        for byte in chunk {
            if *byte != 0 {
                if argument.len() < longest {
                    argument.push(*byte);
                } else {
                    overlong = true;
                }
                continue;
            }
            if !overlong {
                has_profile |= argument == profile;
                has_instance |= argument == instance;
            }
            argument.clear();
            overlong = false;
        }
    }
    if !overlong {
        has_profile |= argument == profile;
        has_instance |= argument == instance;
    }
    scan.carries_identity = has_profile && has_instance;
    Ok(scan)
}

/// The NUL-separated arguments of a `/proc/<pid>/cmdline`, as the bytes the
/// kernel holds.
///
/// OS text rule (issue 79, `docs/architecture.md`): no decode happens here.
/// Identity is the exact bytes of two arguments, so an argument that is not
/// valid UTF-8 cannot change the answer and must not refuse the read. A wrong
/// value would be an identity decision, and comparing bytes keeps that
/// decision exact.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn linux_command_line_arguments(bytes: &[u8]) -> Vec<&[u8]> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|argument| !argument.is_empty())
        .collect()
}

#[cfg(unix)]
fn profile_resources_released(profile_dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(profile_dir) {
        Ok(metadata) if metadata.is_dir() && !crate::platform::is_link_like(&metadata) => Ok(true),
        Ok(_) => Err(PresentError::UnsafePath(profile_dir.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(PresentError::io(profile_dir, error)),
    }
}

#[cfg(windows)]
fn process_identity(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<ProcessIdentity> {
    let script = format!(
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $p=Get-CimInstance Win32_Process -Filter 'ProcessId={pid}' -ErrorAction Stop; if($null -eq $p){{exit 4}}; if($null -eq $p.CommandLine){{exit 5}}; [Console]::Out.Write($p.CommandLine)"
    );
    let powershell = crate::platform::trusted_system_path("WindowsPowerShell/v1.0/powershell.exe")?;
    let output = windows_identity_command(&powershell, &script)
        .output()
        .map_err(|error| PresentError::io(&powershell, error))?;
    if output.status.code() == Some(4) {
        return Ok(ProcessIdentity::Absent);
    }
    if !output.status.success() || output.stdout.len() > 64 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "browser identity query failed or exceeded its bound".to_string(),
        ));
    }
    let command = windows_output_text(&output.stdout);
    refuse_ambiguous_identity_text(&command, profile_dir)?;
    let arguments = windows_command_line_arguments(&command)?;
    let argument_refs = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    if !arguments_prove_identity(&argument_refs, instance_id, profile_dir) {
        return Ok(ProcessIdentity::Reused);
    }
    Ok(ProcessIdentity::Owned)
}

/// The text a `PowerShell` identity query wrote.
///
/// OS text rule (issue 79, `docs/architecture.md`): the text is decoded
/// lossily. `PowerShell` encodes a .NET string, so a lone surrogate in a
/// command line arrives as U+FFFD, and a console that is not UTF-8 can still
/// hand back other bytes. Refusing the read for its encoding would fail
/// `present close` for any browser the user has open. A replacement character
/// cannot tell an invalid unit from a valid U+FFFD, so
/// [`refuse_ambiguous_identity_text`] stops the one case where that could
/// matter, and the instance argument, a random UUID, is exact either way.
#[cfg(any(windows, test))]
fn windows_output_text(stdout: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(stdout)
}

/// Refuses identity text that a lossy decode cannot judge exactly: text that
/// holds U+FFFD while the expected profile argument holds it too. The profile
/// path is then ambiguous with an invalid unit in the process text, which is an
/// identity decision, so the read stops, as it does for any identity it cannot
/// prove.
#[cfg(any(windows, test))]
fn refuse_ambiguous_identity_text(text: &str, profile_dir: &Path) -> Result<()> {
    if text.contains('\u{fffd}') && profile_dir.display().to_string().contains('\u{fffd}') {
        return Err(PresentError::BrowserUnavailable(
            "browser identity cannot be proven exactly: its text and the profile path both hold U+FFFD"
                .to_string(),
        ));
    }
    Ok(())
}

#[cfg(any(windows, test))]
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WindowsProcessRecord {
    process_id: u32,
    name: String,
    command_line: Option<String>,
}

/// The records of the process inventory JSON, decoded as
/// [`windows_output_text`] decodes one command line.
#[cfg(any(windows, test))]
fn windows_inventory_records(stdout: &[u8]) -> Result<Vec<WindowsProcessRecord>> {
    serde_json::from_str(&windows_output_text(stdout)).map_err(|_| {
        PresentError::BrowserUnavailable(
            "Windows browser process inventory was not valid bounded JSON".to_string(),
        )
    })
}

/// The `PowerShell` script that lists the qualified browser processes that can
/// be this session's browser.
///
/// Only a process whose command line holds the instance argument, a random
/// UUID this session chose, or whose command line cannot be read is listed.
/// Every owned process holds that argument, so the filter drops none of them,
/// and an unreadable one is still listed so the inventory refuses it. The
/// listing therefore stays small however many browser processes the user
/// runs, and its size bound never refuses a busy host. `String.Contains` is
/// an ordinal comparison, and the UUID is ASCII hex and hyphens, so it cannot
/// change the script.
#[cfg(any(windows, test))]
fn windows_inventory_script(instance_id: Uuid) -> String {
    format!(
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $n='--cf-present-instance={instance_id}'; $p=@(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object {{$_.Name -in @('chrome.exe','msedge.exe','chromium.exe') -and ($null -eq $_.CommandLine -or $_.CommandLine.Contains($n))}} | Select-Object ProcessId,Name,CommandLine); [Console]::Out.Write((ConvertTo-Json -Compress -InputObject $p))"
    )
}

#[cfg(windows)]
fn owned_process_candidates(instance_id: Uuid, profile_dir: &Path) -> Result<Vec<u32>> {
    let script = windows_inventory_script(instance_id);
    let powershell = crate::platform::trusted_system_path("WindowsPowerShell/v1.0/powershell.exe")?;
    let output = windows_identity_command(&powershell, &script)
        .output()
        .map_err(|error| PresentError::io(&powershell, error))?;
    if !output.status.success() || output.stdout.len() > 4 * 1024 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "Windows browser process inventory failed or exceeded its bound".to_string(),
        ));
    }
    let records = windows_inventory_records(&output.stdout)?;
    if records.len() > 4_096 {
        return Err(PresentError::BrowserUnavailable(
            "Windows browser process inventory exceeded its count bound".to_string(),
        ));
    }
    let mut candidates = Vec::new();
    for record in records {
        if !matches!(
            record.name.to_ascii_lowercase().as_str(),
            "chrome.exe" | "msedge.exe" | "chromium.exe"
        ) {
            return Err(PresentError::BrowserUnavailable(
                "Windows browser process inventory contained an unexpected executable".to_string(),
            ));
        }
        let command = record.command_line.ok_or_else(|| {
            PresentError::BrowserUnavailable(orphan_recovery_message(
                "a qualified Windows browser process has an unreadable command line",
            ))
        })?;
        refuse_ambiguous_identity_text(&command, profile_dir)?;
        let arguments = windows_command_line_arguments(&command)?;
        let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        if arguments_prove_identity(&arguments, instance_id, profile_dir) {
            candidates.push(record.process_id);
            if candidates.len() > 64 {
                return Err(PresentError::BrowserUnavailable(
                    "Windows browser process candidate count exceeded its bound".to_string(),
                ));
            }
        }
    }
    Ok(candidates)
}

#[cfg(windows)]
fn profile_resources_released(profile_dir: &Path) -> Result<bool> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::{
        Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
    };

    let metadata = match fs::symlink_metadata(profile_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(PresentError::io(profile_dir, error)),
    };
    if !metadata.is_dir() || crate::platform::is_link_like(&metadata) {
        return Err(PresentError::UnsafePath(profile_dir.to_path_buf()));
    }

    let sharing = i32::try_from(ERROR_SHARING_VIOLATION).expect("error code fits i32");
    let locking = i32::try_from(ERROR_LOCK_VIOLATION).expect("error code fits i32");
    let mut pending = vec![profile_dir.to_path_buf()];
    let mut examined = 0_usize;
    while let Some(path) = pending.pop() {
        examined += 1;
        if examined > 65_536 {
            return Err(PresentError::BrowserUnavailable(
                "Windows browser profile resource proof exceeded its bound".to_string(),
            ));
        }
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| PresentError::io(&path, error))?;
        if crate::platform::is_link_like(&metadata) {
            return Err(PresentError::UnsafePath(path));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(0).custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT
                | if metadata.is_dir() {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
        );
        match options.open(&path) {
            Ok(_) => {}
            Err(error) if matches!(error.raw_os_error(), Some(code) if code == sharing || code == locking) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(PresentError::io(&path, error)),
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(&path).map_err(|error| PresentError::io(&path, error))? {
                pending.push(
                    entry
                        .map_err(|error| PresentError::io(&path, error))?
                        .path(),
                );
            }
        } else if !metadata.is_file() {
            return Err(PresentError::UnsafePath(path));
        }
    }
    Ok(true)
}

fn orphan_recovery_message(reason: &str) -> String {
    format!(
        "{reason}; no unproven process will be signalled and recovery state was retained. Wait for the process group or tree to exit, or inspect and terminate it through an operator-controlled OS tool, then retry `codeflow present close`"
    )
}

#[cfg(any(windows, test))]
fn windows_identity_command(executable: &Path, script: &str) -> Command {
    let mut command = crate::platform::restricted_command(executable);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ]);
    command
}

#[cfg(windows)]
fn windows_command_line_arguments(command: &str) -> Result<Vec<String>> {
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};

    if command.encode_utf16().count() > 32_767 || command.contains('\0') {
        return Err(PresentError::BrowserUnavailable(
            "browser command line is invalid or exceeded the Windows bound".to_string(),
        ));
    }
    let wide = command
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut count = 0_i32;
    let argv = unsafe { CommandLineToArgvW(wide.as_ptr(), &raw mut count) };
    if argv.is_null() || !(1..=1_024).contains(&count) {
        if !argv.is_null() {
            unsafe { LocalFree(argv.cast()) };
        }
        return Err(PresentError::BrowserUnavailable(
            "browser command line could not be parsed safely".to_string(),
        ));
    }

    let parsed = (|| {
        let count = usize::try_from(count).expect("positive bounded Windows argument count");
        let pointers = unsafe { std::slice::from_raw_parts(argv, count) };
        let mut arguments = Vec::with_capacity(pointers.len());
        for pointer in pointers {
            if pointer.is_null() {
                return Err(PresentError::BrowserUnavailable(
                    "browser command line contained an invalid argument".to_string(),
                ));
            }
            let mut length = 0_usize;
            while length <= 32_767 && unsafe { *pointer.add(length) } != 0 {
                length += 1;
            }
            if length > 32_767 {
                return Err(PresentError::BrowserUnavailable(
                    "browser command-line argument exceeded the Windows bound".to_string(),
                ));
            }
            arguments.push(
                String::from_utf16(unsafe { std::slice::from_raw_parts(*pointer, length) })
                    .map_err(|_| {
                        PresentError::BrowserUnavailable(
                            "browser command line contained invalid UTF-16".to_string(),
                        )
                    })?,
            );
        }
        Ok(arguments)
    })();
    unsafe { LocalFree(argv.cast()) };
    parsed
}

#[cfg(windows)]
fn terminate_qualified_process(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<()> {
    terminate_windows_processes_with(
        pid,
        |candidate| process_identity(candidate, instance_id, profile_dir),
        || owned_process_candidates(instance_id, profile_dir),
        |candidate| terminate_owned_windows_process(candidate, instance_id, profile_dir),
        || profile_resources_released(profile_dir),
    )
}

#[cfg(any(windows, test))]
fn terminate_windows_processes_with<Identity, Candidates, Terminate, Released>(
    pid: u32,
    mut identity: Identity,
    mut candidates: Candidates,
    mut terminate_owned: Terminate,
    mut resources_released: Released,
) -> Result<()>
where
    Identity: FnMut(u32) -> Result<ProcessIdentity>,
    Candidates: FnMut() -> Result<Vec<u32>>,
    Terminate: FnMut(u32) -> Result<()>,
    Released: FnMut() -> Result<bool>,
{
    const MAX_VISITED_PROCESSES: usize = 64;

    let mut pending = vec![pid];
    let mut scheduled = BTreeSet::from([pid]);
    let mut visited = BTreeSet::new();
    while let Some(candidate) = pending.pop() {
        if !visited.insert(candidate) {
            continue;
        }
        match identity(candidate)? {
            ProcessIdentity::Owned => terminate_owned(candidate)?,
            ProcessIdentity::Absent | ProcessIdentity::Reused => {
                for discovered in candidates()? {
                    if visited.contains(&discovered) || !scheduled.insert(discovered) {
                        continue;
                    }
                    if scheduled.len() > MAX_VISITED_PROCESSES {
                        return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
                            "Windows browser recovery exceeded its bounded process worklist",
                        )));
                    }
                    pending.push(discovered);
                }
            }
        }
    }
    if !candidates()?.is_empty() || !resources_released()? {
        return Err(PresentError::BrowserUnavailable(orphan_recovery_message(
            "the owned Windows presentation browser tree still has an exact process or open profile resource",
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn terminate_owned_windows_process(pid: u32, instance_id: Uuid, profile_dir: &Path) -> Result<()> {
    let taskkill = crate::platform::trusted_system_path("taskkill.exe")?;
    let output = windows_terminate_command(&taskkill, pid)
        .output()
        .map_err(|error| PresentError::io(&taskkill, error))?;
    if !output.status.success() || output.stdout.len() + output.stderr.len() > 64 * 1024 {
        return Err(PresentError::BrowserUnavailable(
            "the owned presentation browser process tree did not terminate".to_string(),
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match process_identity(pid, instance_id, profile_dir)? {
            ProcessIdentity::Absent | ProcessIdentity::Reused => return Ok(()),
            ProcessIdentity::Owned => thread::sleep(Duration::from_millis(50)),
        }
    }
    Err(PresentError::BrowserUnavailable(orphan_recovery_message(
        "the exactly owned Windows presentation browser process did not terminate",
    )))
}

#[cfg(any(windows, test))]
fn windows_terminate_command(executable: &Path, pid: u32) -> Command {
    let mut command = crate::platform::restricted_command(executable);
    command.args(["/PID", &pid.to_string(), "/T", "/F"]);
    command
}

fn qualified_browser() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let chrome = PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        if chrome.is_file() {
            return Ok(chrome);
        }
        Err(PresentError::BrowserUnavailable(
            "the qualified macOS Google Chrome route is unavailable; use --no-launch".to_string(),
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        qualified_browser_non_macos()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn qualified_browser_non_macos() -> Result<PathBuf> {
    for path in [
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/snap/bin/chromium",
    ] {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(PresentError::BrowserUnavailable(
        "no qualified Linux/WSL Chrome or Chromium executable was found; use --no-launch"
            .to_string(),
    ))
}

#[cfg(windows)]
fn qualified_browser_non_macos() -> Result<PathBuf> {
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
    };

    let roots = [
        crate::platform::known_folder(&FOLDERID_ProgramFiles),
        crate::platform::known_folder(&FOLDERID_ProgramFilesX86),
        crate::platform::known_folder(&FOLDERID_LocalAppData),
    ];
    for root in roots.into_iter().flatten() {
        for relative in [
            "Google/Chrome/Application/chrome.exe",
            "Microsoft/Edge/Application/msedge.exe",
        ] {
            if let Ok(candidate) = crate::platform::trusted_descendant_file(&root, relative) {
                return Ok(candidate);
            }
        }
    }
    Err(PresentError::BrowserUnavailable(
        "no qualified native-Windows Chrome or Edge executable was found; use --no-launch"
            .to_string(),
    ))
}

fn verify_owned_child(root: &Path, path: &Path) -> Result<()> {
    let canonical_root = root
        .canonicalize()
        .map_err(|error| PresentError::io(root, error))?;
    let canonical = path
        .canonicalize()
        .map_err(|error| PresentError::io(path, error))?;
    if !canonical.starts_with(&canonical_root) {
        return Err(PresentError::UnsafePath(path.to_path_buf()));
    }
    Ok(())
}

fn file_url(path: &Path) -> Result<String> {
    // OS text rule (issue 79), kept strict: the path is the review page the
    // browser is told to open, written into a URL as text. A lossy spelling
    // would open another page, so a path that is not valid UTF-8 is refused
    // with the path named.
    let value = path
        .to_str()
        .ok_or_else(|| PresentError::UnsafePath(path.to_path_buf()))?;
    Ok(encode_file_path(value, cfg!(windows)))
}

fn encode_file_path(value: &str, windows: bool) -> String {
    let mut encoded = String::from("file://");
    if !value.starts_with('/') {
        encoded.push('/');
    }
    for byte in value.as_bytes() {
        if windows && *byte == b'\\' {
            encoded.push('/');
        } else if byte.is_ascii_alphanumeric()
            || matches!(*byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':')
        {
            encoded.push(char::from(*byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    encoded
}

#[cfg(any(all(unix, not(target_os = "macos")), windows, test))]
fn arguments_prove_identity<A: AsRef<[u8]>>(
    arguments: &[A],
    instance_id: Uuid,
    profile_dir: &Path,
) -> bool {
    let profile = format!("--user-data-dir={}", profile_dir.display());
    let instance = format!("--cf-present-instance={instance_id}");
    arguments
        .iter()
        .any(|argument| argument.as_ref() == profile.as_bytes())
        && arguments
            .iter()
            .any(|argument| argument.as_ref() == instance.as_bytes())
}

/// Whether `expected` is one whole argument of a `ps` rendering, which joins
/// the arguments with spaces. Bytes, not text (issue 79): see
/// [`rendered_process_identity`].
#[cfg(any(target_os = "macos", test))]
fn rendered_command_line_contains_argument(command: &[u8], expected: &str) -> bool {
    let expected = expected.as_bytes();
    if expected.is_empty() || command.len() < expected.len() {
        return false;
    }
    command
        .windows(expected.len())
        .enumerate()
        .any(|(start, window)| {
            window == expected
                && command[..start].last().is_none_or(u8::is_ascii_whitespace)
                && command[start + expected.len()..]
                    .first()
                    .is_none_or(u8::is_ascii_whitespace)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `show` reports a window only when the second launch handed it over
    /// (exit 0); a launch that failed fast is an error naming its status.
    #[cfg(unix)]
    #[test]
    fn a_failed_second_launch_opens_no_window() {
        use std::os::unix::process::ExitStatusExt as _;
        assert!(handoff_outcome(std::process::ExitStatus::from_raw(0)).is_ok());
        let failed = handoff_outcome(std::process::ExitStatus::from_raw(21 << 8))
            .expect_err("a non-zero exit is refused");
        assert!(failed.to_string().contains("exit status: 21"), "{failed}");
    }

    /// Every launch keeps off the operator's keychain (TSK-441): a profile
    /// under another HOME made macOS offer to reset the login keychain.
    #[test]
    fn every_launch_uses_a_mock_keychain_and_basic_password_store() {
        let command = configured_browser_launch_command(
            Path::new("browser"),
            "file:///bootstrap.html",
            Path::new("/runtime/browser-profile"),
            Uuid::nil(),
        );
        let arguments: Vec<_> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        for flag in ["--use-mock-keychain", "--password-store=basic"] {
            assert!(
                arguments.iter().any(|argument| argument == flag),
                "{flag} missing: {arguments:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    static PROCESS_GROUP_TEST_LEASE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(target_os = "macos")]
    fn acquire_process_group_test_file_lease() -> fs::File {
        use fs2::FileExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;

        let path = std::env::temp_dir().join("codeflow-present-process-group-tests.lock");
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&path)
            .unwrap();
        file.lock_exclusive().unwrap();
        file
    }

    fn presentation_store() -> (tempfile::TempDir, SessionStore, Uuid, PathBuf) {
        use crate::document::{Block, ParsedDocument, PresentationDocument, Provenance};

        let temp = tempfile::tempdir().unwrap();
        let store = SessionStore::at_root(temp.path().join("project"), "key".to_string()).unwrap();
        let session = store
            .create(ParsedDocument::Supported(PresentationDocument {
                summary: None,
                schema_version: 1,
                title: "Recovery".to_string(),
                language: None,
                provenance: Provenance::default(),
                blocks: vec![Block::Narrative {
                    id: "summary".to_string(),
                    markdown: "Recovery".to_string(),
                }],
            }))
            .unwrap();
        let profile = store
            .runtime_dir(session.id)
            .unwrap()
            .join("browser-profile");
        create_private_dir_all(&profile).unwrap();
        (temp, store, session.id, profile)
    }

    #[test]
    fn per_attempt_launch_recovery_is_consumed_without_overwrite() {
        let (_temp, store, session_id, profile) = presentation_store();
        let instance = Uuid::new_v4();
        let recovery = launch_recovery_path(&profile, instance).unwrap();
        write_launch_recovery(&store, session_id, &recovery, instance, None, &profile).unwrap();
        let second_instance = Uuid::new_v4();
        let second_recovery = launch_recovery_path(&profile, second_instance).unwrap();
        assert_ne!(recovery, second_recovery);

        recover_incomplete_launch(&store, session_id, &profile).unwrap();
        assert!(!recovery.exists());
        assert!(!profile.exists());

        create_private_dir_all(&profile).unwrap();
        write_launch_recovery(
            &store,
            session_id,
            &second_recovery,
            second_instance,
            None,
            &profile,
        )
        .unwrap();
        assert!(second_recovery.exists());
        recover_incomplete_launch(&store, session_id, &profile).unwrap();
        assert!(!second_recovery.exists());
        assert!(!profile.exists());
    }

    #[test]
    fn reused_recovery_pid_converges_without_signalling_the_reused_process() {
        let (_temp, store, session_id, profile) = presentation_store();
        let instance = Uuid::new_v4();
        let recovery = launch_recovery_path(&profile, instance).unwrap();
        write_launch_recovery(
            &store,
            session_id,
            &recovery,
            instance,
            Some(std::process::id()),
            &profile,
        )
        .unwrap();

        recover_incomplete_launch(&store, session_id, &profile).unwrap();
        assert!(!recovery.exists());
        assert!(!profile.exists());
    }

    #[test]
    fn committed_launch_record_is_finalized_without_stopping_registered_identity() {
        let (_temp, store, session_id, profile) = presentation_store();
        let instance = Uuid::new_v4();
        let pid = std::process::id();
        let recovery = launch_recovery_path(&profile, instance).unwrap();
        write_launch_recovery(&store, session_id, &recovery, instance, Some(pid), &profile)
            .unwrap();
        store.set_browser(session_id, pid, instance).unwrap();

        recover_incomplete_launch(&store, session_id, &profile).unwrap();
        assert!(!recovery.exists());
        assert!(profile.exists());
        assert_eq!(
            store.load(session_id).unwrap().browser_instance,
            Some(instance)
        );
        assert!(store.clear_browser(session_id, instance).unwrap());
    }

    #[test]
    fn browser_launch_lease_serializes_recovery() {
        let (_temp, store, session_id, profile) = presentation_store();
        let _lease = store.acquire_browser_launch_lease(session_id).unwrap();
        assert!(matches!(
            recover_incomplete_launch(&store, session_id, &profile),
            Err(PresentError::ServiceUnavailable(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn file_url_refuses_a_path_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/tmp/review\xff.html"));
        assert!(matches!(file_url(path), Err(PresentError::UnsafePath(_))));
    }

    #[test]
    fn file_url_encodes_spaces_and_unicode_bytes() {
        let url = file_url(std::path::Path::new("/tmp/review ü.html")).unwrap();
        assert_eq!(url, "file:///tmp/review%20%C3%BC.html");
        assert_eq!(
            encode_file_path(r"C:\Users\Jürgen\review.html", true),
            "file:///C:/Users/J%C3%BCrgen/review.html"
        );
    }

    #[test]
    fn platform_command_line_identity_requires_exact_profile_and_instance_arguments() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let profile_argument = format!("--user-data-dir={}", profile.display());
        let instance_argument = format!("--cf-present-instance={instance}");
        assert!(arguments_prove_identity(
            &["chrome", &profile_argument, &instance_argument],
            instance,
            profile
        ));
        assert!(!arguments_prove_identity(
            &[
                "chrome",
                &format!("{profile_argument}-other"),
                &instance_argument
            ],
            instance,
            profile
        ));

        let unicode_profile = Path::new("C:/Users/Jürgen Name/レビュー/browser-profile");
        let unicode_argument = format!("--user-data-dir={}", unicode_profile.display());
        assert!(arguments_prove_identity(
            &["chrome", &unicode_argument, &instance_argument],
            instance,
            unicode_profile
        ));
        assert!(!arguments_prove_identity(
            &[
                "chrome",
                &format!("x{unicode_argument}"),
                &instance_argument
            ],
            instance,
            unicode_profile
        ));
    }

    #[test]
    fn rendered_command_line_identity_rejects_prefix_and_suffix_confusion() {
        assert!(rendered_command_line_contains_argument(
            b"chrome --user-data-dir=/tmp/profile --flag",
            "--user-data-dir=/tmp/profile"
        ));
        assert!(!rendered_command_line_contains_argument(
            b"chrome --user-data-dir=/tmp/profile-other --flag",
            "--user-data-dir=/tmp/profile"
        ));
    }

    /// TSK-142 AC-6: under load, `ps` can list a process of any user in
    /// the middle of `exec` with bytes that are not UTF-8. That line is not
    /// ours, so it never fails the inventory, and an owned line is found
    /// whatever else it or its neighbours hold.
    #[test]
    fn a_non_utf8_line_in_the_inventory_never_hides_or_fails_an_owned_process() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let owned =
            format!("--user-data-dir=/state/browser-profile --cf-present-instance={instance}");
        let mut listing = b"  12 /bin/other \xff\xfe arg\n".to_vec();
        listing.extend_from_slice(format!("  34 /bin/sh -c read value {owned}\n").as_bytes());
        listing.extend_from_slice(b"  56 chrome \xc3 ");
        listing.extend_from_slice(format!("{owned}\n").as_bytes());
        listing
            .extend_from_slice(b"  78 \xe2\x82 /bin/sh --user-data-dir=/state/browser-profile\n");
        assert_eq!(
            macos_inventory_candidates(listing.as_slice(), instance, profile).unwrap(),
            [34, 56]
        );
        // A line whose identity is split by a stray byte does not match.
        let split = format!("  90 chrome --user-data-dir=/state/browser-profile\u{fffd} --cf-present-instance={instance}\n");
        assert!(
            macos_inventory_candidates(split.as_bytes(), instance, profile)
                .unwrap()
                .is_empty()
        );
    }

    /// A busy host lists far more than 4 MiB of processes (8 MiB was seen
    /// with 963 processes). The listing has no total bound, so an owned line
    /// after it is still found, and lines over the line bound that do not
    /// hold this session's instance argument are skipped as not ours.
    #[test]
    fn an_inventory_over_four_mib_still_finds_the_owned_process() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let mut listing = Vec::new();
        let filler = "a".repeat(8 * 1024);
        for pid in 0..600 {
            listing.extend_from_slice(format!("{pid:>5} /bin/other {filler}\n").as_bytes());
        }
        let long = "b".repeat(PROCESS_COMMAND_LINE_BOUND * 3);
        listing.extend_from_slice(
            format!("  700 /bin/long --user-data-dir=/state/browser-profile {long}\n").as_bytes(),
        );
        listing.extend_from_slice(
            format!(
                "  800 chrome --user-data-dir=/state/browser-profile --cf-present-instance={instance}"
            )
            .as_bytes(),
        );
        assert!(listing.len() > 4 * 1024 * 1024, "{}", listing.len());
        assert_eq!(
            macos_inventory_candidates(listing.as_slice(), instance, profile).unwrap(),
            [800]
        );
        // The same listing read in small pieces gives the same answer.
        assert_eq!(
            macos_inventory_candidates(
                std::io::BufReader::with_capacity(7, listing.as_slice()),
                instance,
                profile
            )
            .unwrap(),
            [800]
        );
    }

    /// A line too long to keep that holds this session's instance argument
    /// could be ours, so the inventory refuses it rather than skip it,
    /// wherever in the line, and across whichever read boundary, the
    /// argument falls.
    #[test]
    fn an_overlong_line_holding_the_instance_argument_is_refused() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let identity =
            format!("--user-data-dir=/state/browser-profile --cf-present-instance={instance}");
        let padding = "c".repeat(PROCESS_COMMAND_LINE_BOUND + 1);
        for line in [
            format!("  12 chrome {identity} {padding}\n"),
            format!("  12 chrome {padding} {identity}\n"),
            format!("  12 chrome {padding}{instance}-{identity}"),
        ] {
            for capacity in [1, 7, 8192] {
                let refused = macos_inventory_candidates(
                    std::io::BufReader::with_capacity(capacity, line.as_bytes()),
                    instance,
                    profile,
                )
                .expect_err("an overlong line holding the instance is refused");
                assert!(
                    refused.to_string().contains("exceeded its bound"),
                    "{refused}"
                );
            }
        }
        // At the bound the line is kept whole and judged on its arguments.
        let prefix = "  12 chrome ";
        let room = PROCESS_COMMAND_LINE_BOUND - prefix.len() - identity.len() - 1;
        let at_bound = format!("{prefix}{} {identity}\n", "d".repeat(room));
        assert_eq!(at_bound.len(), PROCESS_COMMAND_LINE_BOUND + 1);
        assert_eq!(
            macos_inventory_candidates(at_bound.as_bytes(), instance, profile).unwrap(),
            [12]
        );
    }

    /// The line reader keeps a line up to the bound, ends a last line that
    /// has no newline, and reports the end of the listing.
    #[test]
    fn the_inventory_line_reader_bounds_each_line() {
        let mut line = Vec::new();
        let mut listing = std::io::BufReader::with_capacity(3, b"one\n\ntwo".as_slice());
        let mut next =
            |line: &mut Vec<u8>| read_inventory_line(&mut listing, line, b"xyz").unwrap();
        assert_eq!(next(&mut line), InventoryLine::Whole);
        assert_eq!(line, b"one");
        assert_eq!(next(&mut line), InventoryLine::Whole);
        assert!(line.is_empty());
        assert_eq!(next(&mut line), InventoryLine::Whole);
        assert_eq!(line, b"two");
        assert_eq!(next(&mut line), InventoryLine::End);

        let mut overlong = vec![b'x'; PROCESS_COMMAND_LINE_BOUND + 1];
        overlong.extend_from_slice(b"\nafter\n");
        let mut listing = overlong.as_slice();
        assert_eq!(
            read_inventory_line(&mut listing, &mut line, b"needle").unwrap(),
            InventoryLine::Overlong {
                holds_instance: false
            }
        );
        assert!(line.is_empty());
        assert_eq!(
            read_inventory_line(&mut listing, &mut line, b"needle").unwrap(),
            InventoryLine::Whole
        );
        assert_eq!(line, b"after");
    }

    /// The Windows inventory lists only qualified browser processes that hold
    /// this session's instance argument or whose command line cannot be read,
    /// so many other browser processes never fill its size bound.
    #[test]
    fn the_windows_inventory_lists_only_processes_that_can_be_ours() {
        let instance = Uuid::new_v4();
        let script = windows_inventory_script(instance);
        assert!(
            script.contains(&format!("$n='--cf-present-instance={instance}'")),
            "{script}"
        );
        assert!(
            script.contains("($null -eq $_.CommandLine -or $_.CommandLine.Contains($n))"),
            "{script}"
        );
        assert!(script.contains(
            "Where-Object {$_.Name -in @('chrome.exe','msedge.exe','chromium.exe') -and"
        ));
    }

    #[test]
    fn linux_command_line_decoder_is_nul_exact_and_keeps_non_utf8_bytes() {
        assert_eq!(
            linux_command_line_arguments(b"browser\0\0--flag=value\0"),
            [b"browser".as_slice(), b"--flag=value"]
        );
        assert_eq!(
            linux_command_line_arguments(b"browser\0\xff\0"),
            [b"browser".as_slice(), b"\xff"]
        );
    }

    /// Issue 79, macOS single-process read: the `ps` rendering of the
    /// recorded process can hold bytes that are not UTF-8. The read judges it
    /// by its arguments and never fails for the encoding.
    #[test]
    fn non_utf8_identity_macos_rendering_is_judged_by_its_arguments() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let owned =
            format!("--user-data-dir=/state/browser-profile --cf-present-instance={instance}");
        let mut ours = b"/Applications/Chrome \xff\xfe ".to_vec();
        ours.extend_from_slice(format!("{owned}\n").as_bytes());
        assert_eq!(
            rendered_process_identity(&ours, instance, profile),
            ProcessIdentity::Owned
        );
        // The same bytes without the identity arguments are another process.
        assert_eq!(
            rendered_process_identity(b"/bin/other \xc3 --flag\n", instance, profile),
            ProcessIdentity::Reused
        );
        // Review finding: an invalid byte is not a valid U+FFFD in the
        // profile path, so it cannot stand for it.
        let fffd_profile = Path::new("/state/pro\u{fffd}ile/browser-profile");
        let raw = format!(
            "chrome --user-data-dir=/state/pro\u{fffd}ile/browser-profile --cf-present-instance={instance}\n"
        );
        assert_eq!(
            rendered_process_identity(raw.as_bytes(), instance, fffd_profile),
            ProcessIdentity::Owned
        );
        let mut invalid = b"chrome --user-data-dir=/state/pro\xffile/browser-profile ".to_vec();
        invalid.extend_from_slice(format!("--cf-present-instance={instance}\n").as_bytes());
        assert_eq!(
            rendered_process_identity(&invalid, instance, fffd_profile),
            ProcessIdentity::Reused
        );
        // An invalid byte inside an identity argument breaks it.
        let broken = format!(
            "chrome --user-data-dir=/state/browser-pro\u{fffd}ile --cf-present-instance={instance}\n"
        );
        assert_eq!(
            rendered_process_identity(broken.as_bytes(), instance, profile),
            ProcessIdentity::Reused
        );
    }

    /// Issue 79, Windows single-process read and inventory: the text a
    /// `PowerShell` query wrote is decoded lossily, so an invalid byte in a
    /// command line neither fails the single read nor the whole inventory.
    #[test]
    fn non_utf8_identity_windows_output_is_decoded_lossily() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let mut command = b"chrome.exe \xff ".to_vec();
        command.extend_from_slice(
            format!("--user-data-dir=/state/browser-profile --cf-present-instance={instance}")
                .as_bytes(),
        );
        let text = windows_output_text(&command);
        assert!(text.contains('\u{fffd}'));
        assert!(rendered_command_line_contains_argument(
            text.as_bytes(),
            &format!("--cf-present-instance={instance}")
        ));
        let arguments = text.split(' ').collect::<Vec<_>>();
        assert!(arguments_prove_identity(&arguments, instance, profile));
        refuse_ambiguous_identity_text(&text, profile).unwrap();
    }

    /// Review finding: a lossy decode cannot tell an invalid unit from a valid
    /// U+FFFD, so the one case where that could name the wrong process, a
    /// profile path that holds U+FFFD beside process text that does, is
    /// refused.
    #[test]
    fn non_utf8_identity_windows_text_is_refused_when_the_profile_holds_the_replacement() {
        let ambiguous = Path::new("/state/pro\u{fffd}ile/browser-profile");
        let plain = Path::new("/state/browser-profile");
        let text = windows_output_text(b"chrome.exe \xff --x");
        assert!(refuse_ambiguous_identity_text(&text, ambiguous)
            .unwrap_err()
            .to_string()
            .contains("U+FFFD"));
        refuse_ambiguous_identity_text(&text, plain).unwrap();
        refuse_ambiguous_identity_text("chrome.exe --x", ambiguous).unwrap();
    }

    /// Review finding: an owned record beside unrelated ones is still found
    /// when its command line holds a byte that is not UTF-8. The arguments are
    /// split on spaces here, where the Windows build uses `CommandLineToArgvW`.
    #[test]
    fn non_utf8_windows_inventory_finds_the_owned_record() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let owned = format!(
            "chrome.exe --user-data-dir=/state/browser-profile --cf-present-instance={instance}"
        );
        let json = [
            br#"[{"ProcessId":4,"Name":"chrome.exe","CommandLine":"chrome.exe "#.as_slice(),
            b"\xff",
            br#" --other"},{"ProcessId":9,"Name":"chrome.exe","CommandLine":""#.as_slice(),
            owned.as_bytes(),
            b" \xc3",
            br#""}]"#.as_slice(),
        ]
        .concat();
        let found = windows_inventory_records(&json)
            .unwrap()
            .into_iter()
            .filter(|record| {
                let command = record.command_line.as_deref().unwrap();
                let arguments = command.split(' ').collect::<Vec<_>>();
                arguments_prove_identity(&arguments, instance, profile)
            })
            .map(|record| record.process_id)
            .collect::<Vec<_>>();
        assert_eq!(found, [9]);
    }

    #[test]
    fn non_utf8_windows_inventory_records_parse_and_keep_their_arguments() {
        let json = [
            br#"[{"ProcessId":4,"Name":"other.exe","CommandLine":"other.exe "#.as_slice(),
            b"\xff",
            br#""},{"ProcessId":9,"Name":"chrome.exe","CommandLine":"chrome.exe "#.as_slice(),
            b"\xc3",
            br#" --x"},{"ProcessId":11,"Name":"msedge.exe","CommandLine":null}]"#.as_slice(),
        ]
        .concat();
        let records = windows_inventory_records(&json).unwrap();
        assert_eq!(
            records
                .iter()
                .map(|record| record.process_id)
                .collect::<Vec<_>>(),
            [4, 9, 11]
        );
        assert!(records[1]
            .command_line
            .as_deref()
            .is_some_and(|command| command.contains('\u{fffd}')));
        assert!(records[2].command_line.is_none());
        // Text that is not JSON is still refused.
        assert!(windows_inventory_records(b"not json \xff").is_err());
        assert!(!records[0].name.is_empty());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_process_identity_proves_exact_markers_and_absence() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        fs::create_dir(&profile).unwrap();
        let instance = Uuid::new_v4();
        let mut child = crate::platform::restricted_command("/bin/sh")
            .args([
                "-c",
                "read value || true",
                "cf-present-browser",
                &format!("--user-data-dir={}", profile.display()),
                &format!("--cf-present-instance={instance}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();

        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match process_identity(pid, instance, &profile) {
                Ok(ProcessIdentity::Owned) => break,
                result if Instant::now() < deadline => {
                    let _ = result;
                    thread::sleep(Duration::from_millis(10));
                }
                result => panic!("Linux process identity did not settle: {result:?}"),
            }
        }
        assert_eq!(
            process_identity(pid, Uuid::new_v4(), &profile).unwrap(),
            ProcessIdentity::Reused
        );
        assert!(owned_process_candidates(instance, &profile)
            .unwrap()
            .contains(&pid));

        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert_eq!(
            process_identity(pid, instance, &profile).unwrap(),
            ProcessIdentity::Absent
        );
        assert!(process_identity(u32::MAX, instance, &profile)
            .unwrap_err()
            .to_string()
            .contains("outside the platform range"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_proc_identity_rejects_unsafe_command_line_shapes() {
        let temp = tempfile::tempdir().unwrap();
        let instance = Uuid::new_v4();
        let profile = temp.path().join("browser-profile");

        fs::create_dir_all(temp.path().join("1/cmdline")).unwrap();
        assert!(
            process_identity_from_proc(temp.path(), 1, instance, &profile)
                .unwrap_err()
                .to_string()
                .contains("exceeded its bound")
        );

        fs::create_dir_all(temp.path().join("2")).unwrap();
        fs::write(temp.path().join("2/cmdline"), vec![b'x'; 64 * 1024 + 1]).unwrap();
        assert!(
            process_identity_from_proc(temp.path(), 2, instance, &profile)
                .unwrap_err()
                .to_string()
                .contains("exceeded its bound")
        );

        // Issue 79: a command line that is not UTF-8 is not refused. It is
        // judged by the exact bytes of its arguments.
        fs::create_dir_all(temp.path().join("3")).unwrap();
        fs::write(temp.path().join("3/cmdline"), b"browser\0\xff\0").unwrap();
        assert_eq!(
            process_identity_from_proc(temp.path(), 3, instance, &profile).unwrap(),
            ProcessIdentity::Reused
        );
    }

    /// Issue 79, Linux single-process read: a recorded process that carries
    /// both identity arguments is owned whatever its other arguments hold.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn non_utf8_identity_linux_command_line_is_judged_by_its_argument_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let instance = Uuid::new_v4();
        let profile = temp.path().join("browser-profile");
        let mut ours = b"chrome\0\xff\xfe\0".to_vec();
        ours.extend(owned_cmdline(instance, &profile));
        fs::create_dir_all(temp.path().join("5")).unwrap();
        fs::write(temp.path().join("5/cmdline"), &ours).unwrap();
        assert_eq!(
            process_identity_from_proc(temp.path(), 5, instance, &profile).unwrap(),
            ProcessIdentity::Owned
        );
        // A different instance in the same bytes is another process.
        assert_eq!(
            process_identity_from_proc(temp.path(), 5, Uuid::new_v4(), &profile).unwrap(),
            ProcessIdentity::Reused
        );
    }

    /// The command line of a fake `/proc/<pid>` entry for the inventory.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn fake_proc_entry(proc_root: &Path, pid: u32, cmdline: &[u8]) {
        let dir = proc_root.join(pid.to_string());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("cmdline"), cmdline).unwrap();
    }

    /// The command line of the owned browser, with its two identity
    /// arguments as NUL-separated entries.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn owned_cmdline(instance: Uuid, profile: &Path) -> Vec<u8> {
        format!(
            "chrome\0--user-data-dir={}\0--cf-present-instance={instance}\0",
            profile.display()
        )
        .into_bytes()
    }

    /// Issue 60: any other process of the same user can have a command line
    /// that is not UTF-8 or is over 64 KiB. It cannot be ours, so the
    /// inventory skips it and still finds the owned browser beside it.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_proc_inventory_skips_unrelated_unreadable_command_lines() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let current_uid = unsafe { libc::geteuid() };
        let proc_root = tempfile::tempdir().unwrap();

        fake_proc_entry(proc_root.path(), 4, b"/bin/other\0\xff\xfe\0--flag\0");
        fake_proc_entry(proc_root.path(), 5, &vec![b'x'; 64 * 1024 + 1]);
        // A long command line far over the bound, and one holding only one
        // of the two identity arguments, are not ours either.
        fake_proc_entry(proc_root.path(), 6, &vec![b'y'; 4 * 1024 * 1024]);
        let mut half = b"sh\0\xff\0".to_vec();
        half.extend_from_slice(format!("--cf-present-instance={instance}\0").as_bytes());
        fake_proc_entry(proc_root.path(), 7, &half);
        fake_proc_entry(proc_root.path(), 9, &owned_cmdline(instance, profile));

        assert_eq!(
            owned_process_candidates_from_proc(proc_root.path(), current_uid, instance, profile)
                .unwrap(),
            [9]
        );
    }

    /// Issue 79: a process that carries both identity arguments is ours
    /// whatever else its command line holds, so bytes that are not UTF-8
    /// beside the identity arguments neither hide it nor fail the inventory.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn non_utf8_identity_linux_inventory_finds_an_owned_command_line() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let current_uid = unsafe { libc::geteuid() };
        let proc_root = tempfile::tempdir().unwrap();
        let mut ours = b"chrome\0\xff\xfe\0".to_vec();
        ours.extend(owned_cmdline(instance, profile));
        ours.extend_from_slice(b"\xc3\0");
        fake_proc_entry(proc_root.path(), 8, &ours);
        fake_proc_entry(proc_root.path(), 10, b"other\0\xff\0");
        assert_eq!(
            owned_process_candidates_from_proc(proc_root.path(), current_uid, instance, profile)
                .unwrap(),
            [8]
        );
    }

    /// A process that carries both identity arguments keeps the bound: an
    /// oversize command line of it is refused, never skipped, wherever in
    /// the line the arguments are, and a command line too long to inspect is
    /// refused rather than taken for unrelated.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_proc_inventory_refuses_oversize_owned_identity() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let current_uid = unsafe { libc::geteuid() };
        let refused = |cmdline: &[u8]| {
            let root = tempfile::tempdir().unwrap();
            fake_proc_entry(root.path(), 7, cmdline);
            owned_process_candidates_from_proc(root.path(), current_uid, instance, profile)
                .unwrap_err()
                .to_string()
        };

        // Both arguments first, then over the parse bound.
        let mut bytes = owned_cmdline(instance, profile);
        bytes.extend(vec![b'x'; 64 * 1024]);
        assert!(refused(&bytes).contains("exceeded its bound"));

        // Both arguments after the parse bound, or one crossing it.
        let mut bytes = vec![b'x'; 70 * 1024];
        bytes.push(0);
        bytes.extend(owned_cmdline(instance, profile));
        assert!(refused(&bytes).contains("exceeded its bound"));
        let mut bytes = owned_cmdline(instance, profile);
        bytes.truncate(bytes.len() - 1);
        let mut crossing = vec![b'x'; 64 * 1024 - 20];
        crossing.push(0);
        crossing.extend(bytes);
        crossing.push(0);
        assert!(crossing.len() > 64 * 1024);
        assert!(refused(&crossing).contains("exceeded its bound"));

        // Too long to inspect, whatever it holds.
        assert!(refused(&vec![b'y'; 8 * 1024 * 1024 + 1]).contains("exceeded its bound"));
    }

    #[test]
    fn a_command_line_scan_finds_exact_identity_arguments_in_raw_bytes() {
        let instance = Uuid::new_v4();
        let profile = Path::new("/state/browser-profile");
        let marker = format!("--cf-present-instance={instance}");
        let scan = |bytes: &[u8]| scan_command_line(bytes, instance, profile).unwrap();

        let mut both = b"x\0\xff\0--user-data-dir=/state/browser-profile\0".to_vec();
        both.extend_from_slice(marker.as_bytes());
        let found = scan(&both);
        assert!(found.carries_identity);
        assert_eq!(found.length, both.len() as u64);
        assert_eq!(found.head, both);

        // One argument alone, a longer argument, a prefix and a mention
        // inside another argument are not the identity.
        assert!(!scan(b"--user-data-dir=/state/browser-profile").carries_identity);
        assert!(!scan(b"").carries_identity);
        let mut other = b"--user-data-dir=/state/browser-profile-other\0".to_vec();
        other.extend_from_slice(marker.as_bytes());
        assert!(!scan(&other).carries_identity);
        let mut inside = b"sh\0-c\0".to_vec();
        inside.extend_from_slice(
            format!("--user-data-dir=/state/browser-profile {marker}\0").as_bytes(),
        );
        assert!(!scan(&inside).carries_identity);

        // Far past the parse bound, after a long argument and with the last
        // argument unterminated, both are still found, and only the head is
        // kept.
        let mut long = vec![b'z'; 3 * 1024 * 1024];
        long.push(0);
        long.extend_from_slice(b"--user-data-dir=/state/browser-profile\0");
        long.extend_from_slice(marker.as_bytes());
        let found = scan(&long);
        assert!(found.carries_identity);
        assert_eq!(found.length, long.len() as u64);
        assert_eq!(found.head.len(), 64 * 1024 + 1);
    }

    #[test]
    fn windows_recovery_rejects_a_repeated_contradictory_candidate() {
        let identity_calls = std::cell::Cell::new(0_usize);
        let inventory_calls = std::cell::Cell::new(0_usize);
        let termination_calls = std::cell::Cell::new(0_usize);
        let error = terminate_windows_processes_with(
            7,
            |_| {
                identity_calls.set(identity_calls.get() + 1);
                Ok(ProcessIdentity::Reused)
            },
            || {
                inventory_calls.set(inventory_calls.get() + 1);
                Ok(vec![7])
            },
            |_| {
                termination_calls.set(termination_calls.get() + 1);
                Ok(())
            },
            || Ok(true),
        )
        .unwrap_err();

        assert!(error.to_string().contains("still has an exact process"));
        assert_eq!(identity_calls.get(), 1);
        assert_eq!(inventory_calls.get(), 2);
        assert_eq!(termination_calls.get(), 0);
    }

    #[test]
    fn windows_recovery_deduplicates_candidate_cycles() {
        use std::{cell::RefCell, collections::VecDeque};

        let identity_calls = RefCell::new(Vec::new());
        let inventories = RefCell::new(VecDeque::from([vec![1, 2, 2], vec![2, 1], Vec::new()]));
        terminate_windows_processes_with(
            1,
            |pid| {
                identity_calls.borrow_mut().push(pid);
                Ok(ProcessIdentity::Reused)
            },
            || Ok(inventories.borrow_mut().pop_front().unwrap()),
            |_| panic!("a reused candidate must never be terminated"),
            || Ok(true),
        )
        .unwrap();

        assert_eq!(*identity_calls.borrow(), vec![1, 2]);
        assert!(inventories.borrow().is_empty());
    }

    #[test]
    fn windows_recovery_terminates_only_a_proven_owned_candidate_once() {
        use std::{cell::RefCell, collections::VecDeque};

        let identity_calls = RefCell::new(Vec::new());
        let termination_calls = RefCell::new(Vec::new());
        let inventories = RefCell::new(VecDeque::from([vec![11, 11], Vec::new()]));
        terminate_windows_processes_with(
            7,
            |pid| {
                identity_calls.borrow_mut().push(pid);
                Ok(if pid == 11 {
                    ProcessIdentity::Owned
                } else {
                    ProcessIdentity::Reused
                })
            },
            || Ok(inventories.borrow_mut().pop_front().unwrap()),
            |pid| {
                termination_calls.borrow_mut().push(pid);
                Ok(())
            },
            || Ok(true),
        )
        .unwrap();

        assert_eq!(*identity_calls.borrow(), vec![7, 11]);
        assert_eq!(*termination_calls.borrow(), vec![11]);
        assert!(!termination_calls.borrow().contains(&7));
        assert!(inventories.borrow().is_empty());
    }

    #[test]
    fn windows_recovery_fails_closed_when_the_worklist_limit_is_exhausted() {
        let error = terminate_windows_processes_with(
            1,
            |_| Ok(ProcessIdentity::Reused),
            || Ok((2..=65).collect()),
            |_| panic!("a reused candidate must never be terminated"),
            || panic!("resource proof must not run after worklist exhaustion"),
        )
        .unwrap_err();

        assert!(error.to_string().contains("bounded process worklist"));
    }

    #[cfg(unix)]
    #[test]
    fn orphan_process_group_retains_recovery_state_when_leader_is_absent() {
        use std::os::unix::process::CommandExt as _;

        #[cfg(target_os = "macos")]
        let _process_group_test_lease = PROCESS_GROUP_TEST_LEASE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(target_os = "macos")]
        let _process_group_test_file_lease = acquire_process_group_test_file_lease();

        let mut command = crate::platform::restricted_command("/bin/sh");
        command
            .args(["-c", "sleep 120 &"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let mut leader = command.spawn().unwrap();
        let pid = leader.id();
        leader.wait().unwrap();
        let pid_i32 = i32::try_from(pid).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while process_group_is_absent(pid_i32).unwrap() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let termination =
            terminate_qualified_process(pid, Uuid::new_v4(), Path::new("/state/browser-profile"));
        let group_remained = !process_group_is_absent(pid_i32).unwrap();
        unsafe { libc::kill(-pid_i32, libc::SIGKILL) };
        assert!(termination.is_err());
        assert!(group_remained);
    }

    /// The state letter of a process in `/proc/<pid>/stat`, read for a test.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn test_process_state(pid: u32) -> Option<u8> {
        let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
        linux_stat_group_and_state(&stat).map(|(_, state)| state)
    }

    /// Waits until a child that this test has not reaped is a zombie.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn wait_for_zombie(pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while test_process_state(pid) != Some(b'Z') {
            assert!(Instant::now() < deadline, "process {pid} did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A child that joins the process group `group`, with no I/O.
    #[cfg(unix)]
    fn group_member(group: i32, script: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt as _;

        crate::platform::restricted_command("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(group)
            .spawn()
            .unwrap()
    }

    /// A process group leader that runs until its stdin closes, carrying
    /// `arguments`.
    #[cfg(unix)]
    fn group_leader(arguments: &[String]) -> std::process::Child {
        use std::os::unix::process::CommandExt as _;

        crate::platform::restricted_command("/bin/sh")
            .args(["-c", "read value || true", "cf-present-browser"])
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_stat_line_yields_its_group_and_state_after_the_command_name() {
        assert_eq!(
            linux_stat_group_and_state(b"42 (sleep) Z 1 40 40 0 -1 4194560"),
            Some((40, b'Z'))
        );
        assert_eq!(
            linux_stat_group_and_state(b"42 (a) R 7 (b) S 1 41 41 0"),
            Some((41, b'S'))
        );
        assert_eq!(linux_stat_group_and_state(b"42 (sleep) Z 1"), None);
        assert_eq!(linux_stat_group_and_state(b"42 sleep Z 1 40"), None);
        assert_eq!(linux_stat_group_and_state(b"42 (x) ZZ 1 40 40"), None);
    }

    /// A process can exit between the checks of one `/proc` entry. A read
    /// of its open `cmdline` after it is reaped fails with `ESRCH`, and a
    /// fresh open fails with `ENOENT`; both count as gone, while a permission
    /// error does not.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_proc_read_that_races_with_exit_counts_as_gone() {
        let mut child = crate::platform::restricted_command("/bin/sh")
            .args(["-c", "read value || true"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let path = PathBuf::from(format!("/proc/{}/cmdline", child.id()));
        let mut open = fs::File::open(&path).unwrap();
        drop(child.stdin.take());
        child.wait().unwrap();

        let mut bytes = Vec::new();
        let read = std::io::Read::read_to_end(&mut open, &mut bytes).unwrap_err();
        assert!(proc_entry_exited(&read), "{read:?}");
        let reopened = fs::File::open(&path).unwrap_err();
        assert!(proc_entry_exited(&reopened), "{reopened:?}");
        assert!(!proc_entry_exited(&std::io::Error::from_raw_os_error(
            libc::EACCES
        )));
    }

    /// The `/proc` scan proves an exited group only from readable members
    /// that have all exited; anything else keeps the refusal.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_group_scan_proves_exit_only_from_exited_members() {
        fn proc_root(entries: &[(&str, &[u8])]) -> tempfile::TempDir {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("self")).unwrap();
            for (pid, stat) in entries {
                let dir = root.path().join(pid);
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join("stat"), stat).unwrap();
            }
            root
        }
        let other: (&str, &[u8]) = ("7", b"7 (bash) S 1 7 7 0");
        let zombie: (&str, &[u8]) = ("41", b"41 (sleep) Z 1 40 40 0");
        let dying: (&str, &[u8]) = ("42", b"42 (chrome) X 1 40 40 0");
        let running: (&str, &[u8]) = ("43", b"43 (chrome (gpu)) R 1 40 40 0");

        let exited = proc_root(&[other, zombie, dying]);
        assert!(linux_group_holds_only_exited_members(exited.path(), 40).unwrap());
        let live = proc_root(&[other, zombie, running]);
        assert!(!linux_group_holds_only_exited_members(live.path(), 40).unwrap());
        let unseen = proc_root(&[other]);
        assert!(!linux_group_holds_only_exited_members(unseen.path(), 40).unwrap());
        let malformed = proc_root(&[zombie, ("44", b"44 chrome")]);
        assert!(!linux_group_holds_only_exited_members(malformed.path(), 40).unwrap());
        let oversize = vec![b'x'; 4097];
        let too_long = proc_root(&[zombie, ("45", &oversize)]);
        assert!(!linux_group_holds_only_exited_members(too_long.path(), 40).unwrap());
        let unreadable = proc_root(&[zombie]);
        fs::create_dir(unreadable.path().join("46")).unwrap();
        fs::create_dir(unreadable.path().join("46/stat")).unwrap();
        assert!(!linux_group_holds_only_exited_members(unreadable.path(), 40).unwrap());
        let vanished = proc_root(&[zombie]);
        fs::create_dir(vanished.path().join("47")).unwrap();
        assert!(linux_group_holds_only_exited_members(vanished.path(), 40).unwrap());
    }

    /// The browser's leader has exited and been reaped, and another member of
    /// its group has exited but is not reaped yet, as when the browser was
    /// just closed or its zombies wait on a parent that never reaps. The
    /// group still answers `kill(-pgid, 0)`, yet runs nothing: the browser
    /// has exited. While a live member remains, the check still refuses.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_leaderless_group_of_exited_members_is_absent() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        let instance = Uuid::new_v4();
        let mut leader = group_leader(&[]);
        let pid = leader.id();
        let group = i32::try_from(pid).unwrap();
        let mut exited = group_member(group, "exit 0");
        let mut live = group_member(group, "exec sleep 30");
        wait_for_zombie(exited.id());
        drop(leader.stdin.take());
        leader.wait().unwrap();

        let refused = process_identity(pid, instance, &profile).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("browser process group exists without its verifiable leader"),
            "{refused}"
        );

        live.kill().unwrap();
        live.wait().unwrap();
        assert!(!process_group_is_absent(group).unwrap());
        assert_eq!(
            process_identity(pid, instance, &profile).unwrap(),
            ProcessIdentity::Absent
        );
        exited.wait().unwrap();
    }

    /// The browser's leader has exited and been reaped while a member of its
    /// group is still finishing. The check waits for it, within its bound,
    /// and then reports the browser absent.
    #[cfg(unix)]
    #[test]
    fn a_leaderless_group_that_empties_within_the_wait_is_absent() {
        #[cfg(target_os = "macos")]
        let _process_group_test_lease = PROCESS_GROUP_TEST_LEASE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(target_os = "macos")]
        let _process_group_test_file_lease = acquire_process_group_test_file_lease();

        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        let instance = Uuid::new_v4();
        let mut leader = group_leader(&[]);
        let pid = leader.id();
        let group = i32::try_from(pid).unwrap();
        let mut member = group_member(group, "sleep 0.5");
        let reaper = thread::spawn(move || member.wait().unwrap());
        drop(leader.stdin.take());
        leader.wait().unwrap();
        assert!(!process_group_is_absent(group).unwrap());

        assert_eq!(
            process_identity(pid, instance, &profile).unwrap(),
            ProcessIdentity::Absent
        );
        assert!(reaper.join().unwrap().success());
    }

    /// Closing an owned browser: SIGTERM ends the group, and a member that
    /// has exited stays unreaped. The group is gone, so cleanup succeeds at
    /// once instead of refusing a group without its leader.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_cleanup_treats_a_group_of_exited_members_as_gone() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        fs::create_dir(&profile).unwrap();
        let instance = Uuid::new_v4();
        let mut leader = group_leader(&[
            format!("--user-data-dir={}", profile.display()),
            format!("--cf-present-instance={instance}"),
        ]);
        let stdin = leader.stdin.take();
        let pid = leader.id();
        let group = i32::try_from(pid).unwrap();
        let mut exited = group_member(group, "exit 0");
        wait_for_zombie(exited.id());
        let deadline = Instant::now() + Duration::from_secs(60);
        while process_identity(pid, instance, &profile).unwrap() != ProcessIdentity::Owned {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let reaper = thread::spawn(move || leader.wait().unwrap());

        // Without a look at the members' states the unreaped one keeps the
        // group, and the cleanup spends its whole grace.
        assert_eq!(
            end_qualified_group(pid, instance, &profile).unwrap(),
            GroupEnd::Seen
        );
        assert!(!reaper.join().unwrap().success());
        drop(stdin);
        exited.wait().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_command_line_identity_parses_quoted_unicode_arguments_exactly() {
        let instance = Uuid::new_v4();
        let profile = Path::new(r"C:\Users\Jürgen Name\レビュー\browser-profile");
        let command = format!(
            r#""C:\Program Files\Google\Chrome\Application\chrome.exe" "--user-data-dir={}" "--cf-present-instance={instance}""#,
            profile.display()
        );
        let arguments = windows_command_line_arguments(&command).unwrap();
        let argument_refs = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        assert!(arguments_prove_identity(&argument_refs, instance, profile));

        let suffix = command.replace("browser-profile\"", "browser-profile-other\"");
        let suffix_arguments = windows_command_line_arguments(&suffix).unwrap();
        let suffix_refs = suffix_arguments
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert!(!arguments_prove_identity(&suffix_refs, instance, profile));

        let prefix = command.replace("--cf-present-instance=", "x--cf-present-instance=");
        let prefix_arguments = windows_command_line_arguments(&prefix).unwrap();
        let prefix_refs = prefix_arguments
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert!(!arguments_prove_identity(&prefix_refs, instance, profile));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn process_group_cleanup_requires_and_terminates_the_exact_owned_identity() {
        use std::os::unix::process::CommandExt as _;
        use std::os::unix::process::ExitStatusExt as _;

        let _process_group_test_lease = PROCESS_GROUP_TEST_LEASE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _process_group_test_file_lease = acquire_process_group_test_file_lease();

        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        fs::create_dir(&profile).unwrap();
        let instance = Uuid::new_v4();
        // No TERM trap: macOS `/bin/sh` (bash 3.2) defers a trapped TERM
        // that lands as the `read` builtin starts until `read` returns, so
        // under load the fixture could miss the graceful signal and be
        // escalated to SIGKILL (TSK-142 AC-6). The default action ends it
        // on the signal itself, every time.
        let mut command = crate::platform::restricted_command("/bin/sh");
        command
            .args([
                "-c",
                "read value",
                "cf-present-browser",
                &format!("--user-data-dir={}", profile.display()),
                &format!("--cf-present-instance={instance}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let pid = child.id();
        let waiter = thread::spawn(move || child.wait().unwrap());

        let identity_deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match process_identity(pid, instance, &profile) {
                Ok(ProcessIdentity::Owned) => break,
                result if Instant::now() < identity_deadline => {
                    let _ = result;
                    thread::sleep(Duration::from_millis(10));
                }
                result => panic!("owned process identity did not settle: {result:?}"),
            }
        }
        let wrong = Uuid::new_v4();
        assert_eq!(
            process_identity(pid, wrong, &profile).unwrap(),
            ProcessIdentity::Reused
        );
        assert_eq!(
            end_qualified_group(pid, instance, &profile).unwrap(),
            GroupEnd::Seen
        );
        let status = waiter.join().unwrap();
        drop(stdin);
        // Ended by the graceful signal, never escalated to SIGKILL.
        assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
        assert!(owned_process_candidates(instance, &profile)
            .unwrap()
            .is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn process_group_cleanup_reverifies_before_forced_escalation() {
        use std::io::BufRead as _;
        use std::os::unix::process::CommandExt as _;
        use std::os::unix::process::ExitStatusExt as _;

        let _process_group_test_lease = PROCESS_GROUP_TEST_LEASE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _process_group_test_file_lease = acquire_process_group_test_file_lease();

        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("browser-profile");
        fs::create_dir(&profile).unwrap();
        let instance = Uuid::new_v4();
        // The fixture reports ready only once it ignores TERM, so the
        // graceful signal can never land before the trap and end it early.
        let mut command = crate::platform::restricted_command("/bin/sh");
        command
            .args([
                "-c",
                "trap '' TERM; echo ready; read value",
                "cf-present-browser",
                &format!("--user-data-dir={}", profile.display()),
                &format!("--cf-present-instance={instance}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = command.spawn().unwrap();
        // Held open until the fixture is reaped: `Child::wait` closes a
        // stdin it still owns, and `read` would then end the fixture on EOF
        // before cleanup reached the escalation path.
        let stdin = child.stdin.take().unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n", "the fixture exited before it was ready");
        let pid = child.id();
        let waiter = thread::spawn(move || child.wait().unwrap());
        assert_eq!(
            process_identity(pid, instance, &profile).unwrap(),
            ProcessIdentity::Owned
        );

        assert_eq!(
            end_qualified_group(pid, instance, &profile).unwrap(),
            GroupEnd::Forced
        );
        let status = waiter.join().unwrap();
        drop(stdin);
        assert!(!status.success());
        // Ended by the forced signal: the fixture ignores TERM and its stdin
        // stays open, so only the escalation path can end it.
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");
        assert!(owned_process_candidates(instance, &profile)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn every_external_command_route_uses_the_restricted_environment() {
        let commands = [
            browser_launch_command(Path::new("browser")),
            macos_identity_command(42),
            windows_identity_command(
                Path::new("powershell.exe"),
                "[Console]::Out.Write('identity')",
            ),
            windows_terminate_command(Path::new("taskkill.exe"), 42),
        ];
        for command in &commands {
            let environment = command.get_envs().collect::<Vec<_>>();
            assert!(
                !environment.is_empty(),
                "test host has no allowed runtime environment"
            );
            for secret in [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "OPENAI_API_KEY",
                "AWS_SECRET_ACCESS_KEY",
                "AWS_SESSION_TOKEN",
            ] {
                assert!(environment.iter().all(|(name, _)| *name != secret));
            }
            assert!(environment.iter().any(|(name, value)| matches!(
                name.to_str(),
                Some("HOME" | "SYSTEMROOT")
            ) && value.is_some()));
        }
    }
}
