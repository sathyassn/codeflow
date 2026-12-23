//! The fence watcher on Windows (TSK-1318).
//!
//! A Windows file lock belongs to the process that took it, so a target
//! cannot inherit the gate's fence as it does on Unix. When the gate is
//! killed the OS frees the gate's locks and closes its job handle, which
//! starts the end of the target's tree, with no order between the two, and
//! an older binary could start beside the tree while it is still ending.
//!
//! So a gate that holds fences starts a watcher for each target, outside
//! the target's job, before the target runs. The watcher is this binary run
//! with [`WATCH_ARG`]. It copies the target's job handle out of the gate,
//! takes every fence the gate holds shared for itself, and links the job to
//! a completion port. When the gate ends, however it ends, or signals the
//! release event, the watcher ends the job and waits until the job reports
//! no active process (`JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO`, with the job's
//! `ActiveProcesses` count as a backstop). Only then does it exit, and its
//! fences free. A watcher that cannot start, or cannot hold the fences,
//! stops the target before it runs.
//!
//! An empty job does not yet mean an ended tree (TSK-1317). Windows takes a
//! process out of its job's count as the process starts to exit, before it
//! has closed its handles and freed its memory, and only then signals the
//! process as ended. For a `PowerShell` process that took 15 to 30 ms on a
//! hosted runner, and an older binary got in during it. So the watcher keeps
//! a handle to each process of the job, opened while that process was still
//! counted in it: the suspended target at start, each later one from its
//! `JOB_OBJECT_MSG_NEW_PROCESS` message, and every member the job lists
//! when the gate ends and while the watcher waits, including any announced
//! in a message still queued once the job reads empty. Once the job is
//! empty it waits until every one of those handles is signaled, and only
//! then exits. A member it cannot open at all keeps the fences until its
//! process ID names no process.
//!
//! The gate waits for the watcher only within the target's cleanup grace, as
//! it does for the tree. A process that cannot end keeps the watcher running
//! past that: the gate reports the target's termination as unconfirmed and
//! goes on, and the watcher keeps the fences, even after the gate exits,
//! until the job is empty.
//!
//! Only a binary that names itself with [`designate`] and serves
//! [`WATCH_ARG`] through [`serve`] starts watchers; the `codeflow` binary
//! does both. A watcher that is itself killed closes its job handle, so the
//! gate's kill-on-close handle still ends the tree when the gate dies, and
//! the fence then frees with the gate as it did before TSK-1318.
//!
//! The watcher starts in a new process group with no console window, and
//! ignores console control events, so a Ctrl+C, Ctrl+Break or console
//! close that ends the gate does not end the watcher. A kill that reaches
//! the watcher itself, such as `taskkill /T` on the gate or the end of a job
//! that holds the gate (a CI runner's job, a test harness timeout), still
//! ends the watcher with the gate, and the fence then frees with the gate.

use std::ffi::{c_void, OsString};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{
    DuplicateHandle, GetLastError, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, HANDLE,
    INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectAssociateCompletionPortInformation,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
};
use windows_sys::Win32::System::SystemServices::{
    JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO, JOB_OBJECT_MSG_NEW_PROCESS, JOB_OBJECT_QUERY,
    JOB_OBJECT_SET_ATTRIBUTES, JOB_OBJECT_TERMINATE,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetExitCodeProcess, OpenProcess, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_DUP_HANDLE, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus, OVERLAPPED,
};

/// The first argument that makes this binary a fence watcher.
pub const WATCH_ARG: &str = "__codeflow-fence-watch";

/// The binary started as the fence watcher, named by [`designate`].
static WATCHER: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
type TestLaunch = (PathBuf, Vec<String>, Vec<PathBuf>);

#[cfg(test)]
thread_local! {
    static WATCHER_FOR_TEST: std::cell::RefCell<Option<PathBuf>> = const {
        std::cell::RefCell::new(None)
    };
    static LAUNCH_FOR_TEST: std::cell::RefCell<Option<TestLaunch>> = const {
        std::cell::RefCell::new(None)
    };
}

/// The test binary and the arguments that select its stand-in watcher, for
/// every thread: the runner starts dependency targets on their own threads.
#[cfg(test)]
static STAND_IN_FOR_TEST: std::sync::Mutex<Option<(PathBuf, Vec<String>)>> =
    std::sync::Mutex::new(None);

/// Start `binary` as the fence watcher in this thread only, for a test.
#[cfg(test)]
pub(super) fn watcher_for_test(binary: Option<PathBuf>) {
    WATCHER_FOR_TEST.with(|slot| *slot.borrow_mut() = binary);
}

/// Start `binary` with `leading_args` before the watcher's own arguments as
/// the fence watcher in this whole process, for a test.
#[cfg(test)]
pub(super) fn stand_in_for_test(stand_in: Option<(PathBuf, Vec<String>)>) {
    *STAND_IN_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = stand_in;
}

/// A fence watcher that holds the fences and signals ready like the real
/// one and then never exits while the gate runs. Run by a test as this test
/// binary with the watcher's arguments; without them it returns at once.
#[cfg(test)]
pub(super) fn run_stand_in_for_test() {
    let args: Vec<String> = std::env::args().collect();
    let Some(at) = args.iter().position(|arg| arg == WATCH_ARG) else {
        return;
    };
    let gate_id: u32 = args[at + 1].parse().unwrap();
    let ready_value: usize = args[at + 4].parse().unwrap();
    // SAFETY: opens the gate, which waits for this watcher and so still runs.
    let raw = unsafe { OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, 0, gate_id) };
    assert!(!raw.is_null(), "the stand-in could not open the gate");
    // SAFETY: `raw` is a valid handle owned here exactly once.
    let gate = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    let ready = copy_from(
        gate.as_raw_handle() as HANDLE,
        ready_value,
        EVENT_MODIFY_STATE,
    )
    .unwrap();
    let _held = args[at + 5..]
        .iter()
        .map(|path| crate::testing::gate_guard::hold_fence_for_watcher(std::path::Path::new(path)))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    // SAFETY: the event is open with EVENT_MODIFY_STATE.
    assert_ne!(unsafe { SetEvent(ready.as_raw_handle() as HANDLE) }, 0);
    let handles = [gate.as_raw_handle() as HANDLE];
    // SAFETY: the handle is open for the call. Ending with the gate leaves
    // no process behind the test.
    unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, INFINITE) };
    std::process::exit(0);
}

/// Name the binary to start as the fence watcher: one that calls
/// [`serve`] first thing in `main`. The first name given stays.
pub fn designate(binary: PathBuf) {
    let _ = WATCHER.set(binary);
}

fn watcher() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(binary) = WATCHER_FOR_TEST.with(|slot| slot.borrow().clone()) {
        return Some(binary);
    }
    #[cfg(test)]
    if let Some((binary, _)) = STAND_IN_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        return Some(binary.clone());
    }
    WATCHER.get().cloned()
}

/// The completion key of the job's own messages.
const JOB_KEY: usize = 1;
/// The completion key posted when the gate ends or signals the release.
const END_KEY: usize = 2;
/// How often the job's active count is read while the watcher waits for
/// the job's last process, in milliseconds, should a message be missed.
const BACKSTOP_MS: u32 = 1000;

/// A running fence watcher for one target's job. Releasing or dropping it
/// signals the release, so the watcher ends the job and exits once the job
/// is empty and every one of its processes has finished exiting. Neither
/// waits: the runner polls [`Self::finished`] under the target's cleanup
/// grace, and a watcher still running past that keeps its fences.
pub(super) struct JobWatch {
    release: OwnedHandle,
    child: Child,
}

impl JobWatch {
    /// Start a watcher for `job` that holds every fence this process
    /// holds, and return once it holds them. `None` when this process
    /// holds no fence.
    ///
    /// # Errors
    ///
    /// When this process holds a fence but no watcher binary is designated,
    /// when the watcher cannot be started, or when it ends before it holds
    /// the fences; the watcher is then ended.
    pub(super) fn start(job: HANDLE) -> std::io::Result<Option<Self>> {
        #[cfg(test)]
        let test_launch = LAUNCH_FOR_TEST.with(|slot| slot.borrow().clone());
        #[cfg(not(test))]
        let test_launch: Option<(PathBuf, Vec<String>, Vec<PathBuf>)> = None;

        let (binary, leading, fences) = if let Some(launch) = test_launch {
            launch
        } else {
            let fences = crate::testing::gate_guard::watched_fence_paths();
            if fences.is_empty() {
                return Ok(None);
            }
            let Some(binary) = watcher() else {
                return Err(std::io::Error::other(
                    "this process holds a fence but no fence watcher binary is designated",
                ));
            };
            #[cfg(test)]
            let leading = STAND_IN_FOR_TEST
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .map_or_else(Vec::new, |(_, leading)| leading.clone());
            #[cfg(not(test))]
            let leading: Vec<String> = Vec::new();
            (binary, leading, fences)
        };
        let release = new_event()?;
        let ready = new_event()?;
        let mut command = Command::new(&binary);
        if !leading.is_empty() {
            command.args(&leading);
        }
        let mut child = command
            .arg(WATCH_ARG)
            .arg(std::process::id().to_string())
            .arg((job as usize).to_string())
            .arg((release.as_raw_handle() as usize).to_string())
            .arg((ready.as_raw_handle() as usize).to_string())
            .args(&fences)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Outside the gate's console group and console, so the gate's
            // Ctrl+C, Ctrl+Break or console close does not reach it.
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| {
                std::io::Error::other(format!("{} could not start: {error}", binary.display()))
            })?;
        // The watcher copies the handles out of this process, which stays
        // alive here, so its process ID cannot be reused meanwhile.
        let handles = [
            ready.as_raw_handle() as HANDLE,
            child.as_raw_handle() as HANDLE,
        ];
        // SAFETY: both handles are open for the call.
        let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        if woke == WAIT_OBJECT_0 {
            return Ok(Some(Self { release, child }));
        }
        let failed = (woke != WAIT_OBJECT_0 + 1).then(std::io::Error::last_os_error);
        let _ = child.kill();
        let status = child.wait();
        Err(std::io::Error::other(match (failed, status) {
            (Some(error), _) => format!("the wait for it failed: {error}"),
            (None, Ok(status)) => format!(
                "it ended before it held the fence ({status}); its message, if any, is above"
            ),
            (None, Err(error)) => format!("it ended before it held the fence: {error}"),
        }))
    }

    /// Signal the release, so the watcher ends the job and exits once the
    /// job is empty and every one of its processes has finished exiting.
    /// Signaling again changes nothing.
    pub(super) fn release(&self) {
        // SAFETY: the event is open; a failure leaves the gate's own exit
        // as the watcher's signal.
        unsafe { SetEvent(self.release.as_raw_handle() as HANDLE) };
    }

    /// Whether the watcher has exited, so it holds no fence. A status that
    /// cannot be read counts as still running.
    pub(super) fn finished(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }
}

impl Drop for JobWatch {
    fn drop(&mut self) {
        // A Drop must never block the gate on a process that cannot end. The
        // watcher stays alive after this handle closes and keeps the fences.
        self.release();
    }
}

/// A new unnamed, manual-reset event, not signaled and not inheritable.
fn new_event() -> std::io::Result<OwnedHandle> {
    // SAFETY: null attributes and name give a private, non-inheritable event.
    let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is a valid handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) })
}

/// A copy of the handle `value` of the process `source`, owned by this
/// process, with `access` only and not inheritable.
fn copy_from(source: HANDLE, value: usize, access: u32) -> Result<OwnedHandle, String> {
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: `source` is open with PROCESS_DUP_HANDLE; `copy` is written
    // only on success.
    let done = unsafe {
        DuplicateHandle(
            source,
            value as HANDLE,
            GetCurrentProcess(),
            &raw mut copy,
            access,
            0,
            0,
        )
    };
    if done == 0 {
        return Err(format!(
            "a handle could not be copied from the gate: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: the copy is a valid handle owned here exactly once.
    Ok(unsafe { OwnedHandle::from_raw_handle(copy as RawHandle) })
}

/// Run as the fence watcher when this process was started with
/// `WATCH_ARG`, returning its exit code; `None` otherwise. A binary that
/// [`designate`]s itself calls this first thing in `main`.
#[must_use]
pub fn serve() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(WATCH_ARG)) {
        return None;
    }
    // Ignore console control events, so only the gate's end or its release
    // ends the watcher. A failure leaves the new process group and the
    // missing console window as the guard.
    // SAFETY: a null handler with TRUE only sets this process to ignore
    // Ctrl+C; no callback is registered.
    unsafe { SetConsoleCtrlHandler(None, 1) };
    Some(match watch(&args.collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("codeflow fence watcher: {message}");
            ExitCode::FAILURE
        }
    })
}

/// The watcher's whole life: copy the handles, hold the fences, signal
/// ready, then wait for the gate's end and the job's.
fn watch(args: &[OsString]) -> Result<(), String> {
    let number = |index: usize| -> Result<usize, String> {
        args.get(index)
            .and_then(|arg| arg.to_str())
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| format!("argument {} is not a number", index + 1))
    };
    let gate_id = u32::try_from(number(0)?).map_err(|_| "the gate ID is too large")?;
    // SAFETY: opens the gate, which waits for this watcher and so still runs.
    let raw = unsafe { OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, 0, gate_id) };
    if raw.is_null() {
        return Err(format!(
            "the gate could not be opened: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `raw` is a valid handle owned here exactly once.
    let gate = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    let source = gate.as_raw_handle() as HANDLE;
    let job = copy_from(
        source,
        number(1)?,
        JOB_OBJECT_QUERY | JOB_OBJECT_SET_ATTRIBUTES | JOB_OBJECT_TERMINATE,
    )?;
    let release = copy_from(source, number(2)?, SYNCHRONIZATION_SYNCHRONIZE)?;
    let ready = copy_from(source, number(3)?, EVENT_MODIFY_STATE)?;
    let held = args[4..]
        .iter()
        .map(|path| crate::testing::gate_guard::hold_fence_for_watcher(std::path::Path::new(path)))
        .collect::<Result<Vec<_>, _>>()?;
    // SAFETY: a new port with no file; the handle stays open until exit,
    // so the thread below may post to it.
    let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
    if port.is_null() {
        return Err(format!(
            "its completion port could not be created: {}",
            std::io::Error::last_os_error()
        ));
    }
    let association = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: std::ptr::without_provenance_mut(JOB_KEY),
        CompletionPort: port,
    };
    let size = u32::try_from(std::mem::size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>())
        .expect("the port structure fits in u32");
    // SAFETY: the pointer and size describe `association`, which outlives
    // the call.
    let linked = unsafe {
        SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectAssociateCompletionPortInformation,
            std::ptr::from_ref(&association).cast::<c_void>(),
            size,
        )
    };
    if linked == 0 {
        return Err(format!(
            "the job could not be linked to its port: {}",
            std::io::Error::last_os_error()
        ));
    }
    // The target is still suspended, so the job lists it and it cannot end
    // before its handle is open. Later processes arrive as messages.
    let mut tree = Tree::new(job.as_raw_handle() as HANDLE);
    if !tree.add_listed() {
        return Err(format!(
            "the job's processes could not be listed: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: the event is open with EVENT_MODIFY_STATE.
    if unsafe { SetEvent(ready.as_raw_handle() as HANDLE) } == 0 {
        return Err(format!(
            "it could not signal ready: {}",
            std::io::Error::last_os_error()
        ));
    }
    let port_value = port as usize;
    std::thread::spawn(move || {
        let handles = [
            gate.as_raw_handle() as HANDLE,
            release.as_raw_handle() as HANDLE,
        ];
        // SAFETY: both handles are open while this thread owns them.
        unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        // SAFETY: the port stays open for the life of the process.
        unsafe { PostQueuedCompletionStatus(port_value as HANDLE, 0, END_KEY, std::ptr::null()) };
    });
    wait_for_tree(port, job.as_raw_handle() as HANDLE, &mut tree);
    // The tree is gone: the fences free as this process exits.
    drop(held);
    Ok(())
}

/// Wait until the gate ends or the job empties by itself, end the job in
/// the first case, then wait until the job is empty and every process of
/// `tree` has ended.
fn wait_for_tree(port: HANDLE, job: HANDLE, tree: &mut Tree) {
    let ended_by_itself = loop {
        match next_message(port, INFINITE) {
            Some((JOB_KEY, JOB_OBJECT_MSG_NEW_PROCESS, pid)) => tree.add(pid),
            // The job emptied by itself: wait for its last processes below.
            Some((JOB_KEY, JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO, _)) => break true,
            Some((END_KEY, ..)) => break false,
            Some(_) => {}
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    if !ended_by_itself {
        // Open every member before the kill takes it out of the job's list.
        tree.add_listed();
        // SAFETY: the handle carries JOB_OBJECT_TERMINATE.
        unsafe { TerminateJobObject(job, 1) };
        loop {
            tree.add_listed();
            if job_is_empty(job) {
                break;
            }
            match next_message(port, BACKSTOP_MS) {
                Some((JOB_KEY, JOB_OBJECT_MSG_NEW_PROCESS, pid)) => tree.add(pid),
                Some((JOB_KEY, JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO, _)) => break,
                Some(_) => {}
                // A timeout, or a failed wait: read the count again, after a
                // pause so that a wait that fails at once cannot spin.
                None => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        }
    }
    drain_and_wait(port, tree);
}

/// Once the job reads empty: keep every process announced in a message
/// still queued, since a process that joined before the job emptied was
/// announced before the emptiness was, then wait for every kept process,
/// as the job's last processes may still be exiting.
fn drain_and_wait(port: HANDLE, tree: &mut Tree) {
    while let Some((key, message, pid)) = next_message(port, 0) {
        if key == JOB_KEY && message == JOB_OBJECT_MSG_NEW_PROCESS {
            tree.add(pid);
        }
    }
    tree.wait();
}

/// Handles to the processes of one job, each opened while the process was
/// counted in the job, so the watcher can wait until every one of them has
/// ended (TSK-1317). The job's count drops as a process starts to exit; its
/// handle is signaled only once it has closed its handles and freed its
/// memory. A handle already signaled is dropped as the next one is added.
struct Tree {
    job: HANDLE,
    members: Vec<(u32, OwnedHandle)>,
    /// Members this user could not open at all. Each keeps the fences held
    /// until its ID names no process.
    unopenable: Vec<u32>,
    open: Opener,
}

/// Open the process with an ID for the access given, or the Windows error.
type Opener = fn(u32, u32) -> Result<OwnedHandle, u32>;

fn open_process(pid: u32, access: u32) -> Result<OwnedHandle, u32> {
    // SAFETY: requests only the access given, with no handle inheritance;
    // this does not change the process.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        // SAFETY: reads this thread's last error, set by the failed call.
        return Err(unsafe { GetLastError() });
    }
    // SAFETY: `raw` is a valid handle owned here exactly once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) })
}

impl Tree {
    fn new(job: HANDLE) -> Self {
        Self {
            job,
            members: Vec::new(),
            unopenable: Vec::new(),
            open: open_process,
        }
    }

    /// Keep a handle to the process `pid`, announced or listed as a member
    /// of the job. An ID that names no process means that process has
    /// ended. A process that can be waited on but not queried is kept
    /// unchecked. One that cannot be opened at all is kept as unopenable,
    /// which holds the fences until its ID names no process. An open
    /// process is dropped only when it is confirmed to be outside the job
    /// and still running: no member can leave the job alive, since it
    /// allows no breakaway, so that ID now names a different live process.
    /// Any reading that fails keeps the handle.
    fn add(&mut self, pid: usize) {
        self.members.retain(|(_, handle)| !signaled(handle));
        let Ok(pid) = u32::try_from(pid) else {
            return;
        };
        if self.members.iter().any(|(id, _)| *id == pid) || self.unopenable.contains(&pid) {
            return;
        }
        let handle = match (self.open)(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)
        {
            Ok(handle) => handle,
            Err(ERROR_INVALID_PARAMETER) => return,
            Err(_) => {
                match (self.open)(pid, PROCESS_SYNCHRONIZE) {
                    Ok(handle) => self.members.push((pid, handle)),
                    Err(ERROR_INVALID_PARAMETER) => {}
                    Err(_) => self.unopenable.push(pid),
                }
                return;
            }
        };
        if signaled(&handle) || (outside_job(&handle, self.job) && still_active(&handle)) {
            return;
        }
        self.members.push((pid, handle));
    }

    /// Keep a handle to every process the job lists now. Whether the list
    /// could be read; a list cut short by a job that grew meanwhile is read
    /// again, a few times.
    fn add_listed(&mut self) -> bool {
        let header = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / std::mem::size_of::<usize>();
        let mut room = 64_usize;
        for _ in 0..4 {
            let mut buffer = vec![0_usize; header + room];
            let Ok(size) = u32::try_from(buffer.len() * std::mem::size_of::<usize>()) else {
                return false;
            };
            // SAFETY: the buffer is usize-aligned and `size` bytes long, as
            // the list's header and IDs need; the handle carries
            // JOB_OBJECT_QUERY.
            let read = unsafe {
                QueryInformationJobObject(
                    self.job,
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast::<c_void>(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            // SAFETY: the buffer starts with the list's header, written by
            // the call, or zeroes.
            let list = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            let assigned = list.NumberOfAssignedProcesses as usize;
            let listed = (list.NumberOfProcessIdsInList as usize).min(room);
            if read == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != i32::try_from(ERROR_MORE_DATA).ok() {
                    return false;
                }
            }
            for &pid in &buffer[header..header + listed] {
                self.add(pid);
            }
            if read != 0 {
                return true;
            }
            room = assigned.max(room) * 2;
        }
        false
    }

    /// Wait until every kept process has ended, and every unopenable
    /// member's ID names no process. An unopenable ID that can now be opened
    /// for waiting is waited on, even if another process took it, so a doubt
    /// holds the fences longer. A process that cannot end keeps the watcher,
    /// and so its fences, as long as it lasts.
    fn wait(&mut self) {
        loop {
            for (_, handle) in self.members.drain(..) {
                // SAFETY: the handle is open for the call.
                unsafe { WaitForSingleObject(handle.as_raw_handle() as HANDLE, INFINITE) };
            }
            let open = self.open;
            let mut waitable = Vec::new();
            self.unopenable
                .retain(|&pid| match open(pid, PROCESS_SYNCHRONIZE) {
                    Ok(handle) => {
                        waitable.push((pid, handle));
                        false
                    }
                    Err(error) => error != ERROR_INVALID_PARAMETER,
                });
            self.members = waitable;
            if self.members.is_empty() && self.unopenable.is_empty() {
                return;
            }
            if self.members.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(u64::from(BACKSTOP_MS)));
            }
        }
    }
}

/// Whether the process behind `handle` has ended. A failed wait counts as
/// not ended.
fn signaled(handle: &OwnedHandle) -> bool {
    // SAFETY: the handle is open for the call, which does not wait.
    unsafe { WaitForSingleObject(handle.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 }
}

/// Whether the process is confirmed to be outside `job`. A failed reading
/// counts as inside.
fn outside_job(process: &OwnedHandle, job: HANDLE) -> bool {
    let mut inside = 1;
    // SAFETY: the process handle carries limited query access and the job
    // handle JOB_OBJECT_QUERY; `inside` is written only on success.
    let read = unsafe { IsProcessInJob(process.as_raw_handle() as HANDLE, job, &raw mut inside) };
    read != 0 && inside == 0
}

/// Whether the process is confirmed to be running, not exiting. A failed
/// reading counts as exiting, so the handle is kept.
fn still_active(process: &OwnedHandle) -> bool {
    let mut code = 0_u32;
    // SAFETY: the handle carries limited query access; `code` is written
    // only on success.
    let read = unsafe { GetExitCodeProcess(process.as_raw_handle() as HANDLE, &raw mut code) };
    read != 0 && code == STILL_ACTIVE.cast_unsigned()
}

/// The next message on `port` within `wait_ms`, as its key, its message and
/// its value, which for a job message is the process ID it concerns.
fn next_message(port: HANDLE, wait_ms: u32) -> Option<(usize, u32, usize)> {
    let mut message = 0_u32;
    let mut key = 0_usize;
    let mut overlapped: *mut OVERLAPPED = std::ptr::null_mut();
    // SAFETY: every out pointer is valid for the call.
    let got = unsafe {
        GetQueuedCompletionStatus(
            port,
            &raw mut message,
            &raw mut key,
            &raw mut overlapped,
            wait_ms,
        )
    };
    (got != 0).then_some((key, message, overlapped.addr()))
}

/// Whether the job `job` has no active process. A count that cannot be
/// read counts as not empty, so the fences stay held.
fn job_is_empty(job: HANDLE) -> bool {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    let size = u32::try_from(std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
        .expect("the accounting structure fits in u32");
    // SAFETY: the pointer and size describe `info`; the handle carries
    // JOB_OBJECT_QUERY.
    let read = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            std::ptr::from_mut(&mut info).cast::<c_void>(),
            size,
            std::ptr::null_mut(),
        )
    };
    read != 0 && info.ActiveProcesses == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    fn sleeper() -> Child {
        Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn new_job() -> OwnedHandle {
        // SAFETY: null attributes and name give a private, unnamed job.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!raw.is_null(), "{}", std::io::Error::last_os_error());
        // SAFETY: `raw` is a valid handle owned here exactly once.
        unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) }
    }

    fn assign(job: &OwnedHandle, child: &Child) {
        // SAFETY: both handles are open for the call.
        let assigned = unsafe {
            AssignProcessToJobObject(
                job.as_raw_handle() as HANDLE,
                child.as_raw_handle() as HANDLE,
            )
        } != 0;
        assert!(assigned, "{}", std::io::Error::last_os_error());
    }

    /// Run `work` on its own thread and return whether it is still running
    /// after a short wait, with its handle.
    fn still_waiting_after_a_pause(
        work: impl FnOnce() + Send + 'static,
    ) -> (bool, std::thread::JoinHandle<()>) {
        let thread = std::thread::spawn(work);
        std::thread::sleep(std::time::Duration::from_millis(500));
        (!thread.is_finished(), thread)
    }

    /// TSK-1317 AC-2: the watcher keeps a handle to each process the job
    /// lists, never to a running process outside the job that took a freed
    /// ID, and its wait ends only once each kept process has ended.
    #[test]
    fn the_tree_keeps_the_jobs_members_and_waits_for_each_to_end() {
        let owned = new_job();
        let job = owned.as_raw_handle() as HANDLE;
        let mut member = sleeper();
        let mut outsider = sleeper();
        assign(&owned, &member);

        let mut tree = Tree::new(job);
        assert!(tree.add_listed(), "the job's list can be read");
        tree.add(outsider.id() as usize);
        tree.add(member.id() as usize);
        let kept: Vec<u32> = tree.members.iter().map(|(pid, _)| *pid).collect();
        assert_eq!(kept, vec![member.id()], "only the member is kept, once");

        // SAFETY: the handle carries every access, terminate included.
        unsafe { TerminateJobObject(job, 1) };
        tree.wait();
        assert!(
            member.try_wait().unwrap().is_some(),
            "the wait ended only once the member had ended"
        );
        assert!(tree.members.is_empty());
        assert!(
            outsider.try_wait().unwrap().is_none(),
            "the outsider was never touched"
        );
        outsider.kill().unwrap();
        outsider.wait().unwrap();
        member.wait().unwrap();
    }

    /// Whether the stand-in unopenable process still runs.
    static UNOPENABLE_RUNS: AtomicBool = AtomicBool::new(true);

    /// An opener for which the process is denied while it runs, then names
    /// no process.
    fn deny_while_it_runs(_pid: u32, _access: u32) -> Result<OwnedHandle, u32> {
        Err(if UNOPENABLE_RUNS.load(Ordering::SeqCst) {
            ERROR_ACCESS_DENIED
        } else {
            ERROR_INVALID_PARAMETER
        })
    }

    /// TSK-1317 AC-2: a member that cannot be opened at all keeps the wait,
    /// and so the fences, until its ID names no process.
    #[test]
    fn an_unopenable_member_keeps_the_wait_until_its_id_names_no_process() {
        let owned = new_job();
        let job = owned.as_raw_handle() as usize;
        UNOPENABLE_RUNS.store(true, Ordering::SeqCst);
        let (waiting, thread) = still_waiting_after_a_pause(move || {
            let mut tree = Tree::new(job as HANDLE);
            tree.open = deny_while_it_runs;
            tree.add(4242);
            assert_eq!(tree.unopenable, vec![4242], "the member is kept");
            tree.wait();
        });
        assert!(
            waiting,
            "the wait goes on while the member's ID names a process"
        );
        UNOPENABLE_RUNS.store(false, Ordering::SeqCst);
        thread.join().unwrap();
    }

    /// TSK-1317 AC-2: a process that joins the job late and is found only
    /// by draining the port, after the job read empty, is still waited on.
    #[test]
    fn a_late_joiner_found_by_draining_the_port_is_waited_on() {
        let owned = new_job();
        let job = owned.as_raw_handle() as HANDLE;
        // SAFETY: a new port with no file, closed when the test ends.
        let port =
            unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        assert!(!port.is_null(), "{}", std::io::Error::last_os_error());
        // SAFETY: `port` is a valid handle owned here exactly once.
        let port_owned = unsafe { OwnedHandle::from_raw_handle(port as RawHandle) };
        let association = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: std::ptr::without_provenance_mut(JOB_KEY),
            CompletionPort: port,
        };
        // SAFETY: the pointer and size describe `association`.
        let linked = unsafe {
            SetInformationJobObject(
                job,
                JobObjectAssociateCompletionPortInformation,
                std::ptr::from_ref(&association).cast::<c_void>(),
                u32::try_from(std::mem::size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>()).unwrap(),
            )
        };
        assert_ne!(linked, 0, "{}", std::io::Error::last_os_error());
        // Joins after the link, so the job announces it on the port; the
        // tree has not listed it.
        let mut joiner = sleeper();
        assign(&owned, &joiner);

        let (job_value, port_value) = (job as usize, port as usize);
        let (waiting, thread) = still_waiting_after_a_pause(move || {
            let mut tree = Tree::new(job_value as HANDLE);
            drain_and_wait(port_value as HANDLE, &mut tree);
        });
        assert!(waiting, "the drained joiner is waited on while it runs");
        // SAFETY: the handle carries every access, terminate included.
        unsafe { TerminateJobObject(job, 1) };
        thread.join().unwrap();
        assert!(joiner.try_wait().unwrap().is_some(), "the joiner had ended");
        joiner.wait().unwrap();
        drop(port_owned);
    }

    fn new_kill_on_close_job() -> OwnedHandle {
        let owned = new_job();
        // SAFETY: an all-zero JOBOBJECT_EXTENDED_LIMIT_INFORMATION is valid
        // (no limits); only the kill-on-close flag is set.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .expect("the limit structure fits in u32");
        // SAFETY: the pointer and size describe `limits`, which outlives
        // the call.
        let set = unsafe {
            SetInformationJobObject(
                owned.as_raw_handle() as HANDLE,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast::<c_void>(),
                size,
            )
        };
        assert_ne!(set, 0, "{}", std::io::Error::last_os_error());
        owned
    }

    /// Not a test on its own: runs the real fence watcher (`watch`) for
    /// [`killing_the_watcher_still_ends_the_targets_tree`]. Without the
    /// watcher's argument it returns at once.
    #[test]
    fn fence_watcher_for_killed_watcher_test() {
        let args: Vec<OsString> = std::env::args_os().collect();
        let Some(at) = args
            .iter()
            .position(|arg| arg == std::ffi::OsStr::new(WATCH_ARG))
        else {
            return;
        };
        watch(&args[at + 1..]).unwrap();
        std::process::exit(0);
    }

    /// TSK-1317 AC-3: when the watcher itself is killed, its job handle and
    /// fence hold close with it, and when the gate's own job handle closes
    /// the kill-on-close job still ends the target's tree.
    #[test]
    fn killing_the_watcher_still_ends_the_targets_tree() {
        struct ResetLaunch;
        impl Drop for ResetLaunch {
            fn drop(&mut self) {
                LAUNCH_FOR_TEST.with(|slot| *slot.borrow_mut() = None);
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let fence = dir.path().join("full-gate.lock");
        let owned = new_kill_on_close_job();
        let job = owned.as_raw_handle() as HANDLE;
        let mut member = sleeper();
        assign(&owned, &member);

        let _reset = ResetLaunch;
        LAUNCH_FOR_TEST.with(|slot| {
            *slot.borrow_mut() = Some((
                std::env::current_exe().unwrap(),
                vec![
                    "--exact".to_string(),
                    "testing::runner::job_watch::tests::fence_watcher_for_killed_watcher_test"
                        .to_string(),
                    "--nocapture".to_string(),
                ],
                vec![fence.clone()],
            ));
        });
        let mut watcher = JobWatch::start(job)
            .unwrap()
            .expect("the test launch always starts a watcher");
        assert!(!watcher.finished(), "the watcher is running");
        assert!(
            !crate::testing::gate_guard::fence_is_free_for_test(&fence),
            "the watcher holds the fence while alive"
        );
        assert!(
            member.try_wait().unwrap().is_none(),
            "the target is running"
        );

        // Kill the watcher itself; its fence frees and its copy of the job
        // handle closes.
        watcher.child.kill().unwrap();
        watcher.child.wait().unwrap();
        assert!(
            crate::testing::gate_guard::fence_is_free_for_test(&fence),
            "the fence frees once the killed watcher exits"
        );

        // Drop the gate's own job handle (simulating the gate ending after
        // its watcher was killed); the kill-on-close job ends the target.
        drop(watcher);
        drop(owned);
        // SAFETY: the child's process handle stays open while `member` is alive.
        let waited = unsafe { WaitForSingleObject(member.as_raw_handle() as HANDLE, 5_000) };
        assert_eq!(
            waited, WAIT_OBJECT_0,
            "the target tree ended after the killed watcher and gate closed the job"
        );
        assert!(member.try_wait().unwrap().is_some(), "the target had ended");
        member.wait().unwrap();
    }
}
