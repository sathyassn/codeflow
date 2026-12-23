//! The Git children this process waits for, so that a guard whose own
//! deadline ends the process ends them first (TSK-1774). An operating system
//! leaves the child of an ended process running, and a Git that never
//! answers would stay for good.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

struct Entry {
    child: Child,
    /// Its exit is known, so its process id may belong to another process.
    reaped: bool,
}

impl Entry {
    /// Kill the child and, on Unix, the process group it leads, such as an
    /// SSH or credential helper it started. Without a group of its own only
    /// the child is killed: no other group can have the id of a child that
    /// nobody has reaped.
    fn kill(&mut self) {
        if self.reaped {
            return;
        }
        #[cfg(unix)]
        if let Ok(group) = i32::try_from(self.child.id()) {
            // SAFETY: killpg has no memory preconditions, and the child is
            // not reaped, so the id is its own.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
    }
}

#[derive(Default)]
struct Children {
    next: u64,
    running: BTreeMap<u64, Entry>,
}

static CHILDREN: Mutex<Children> = Mutex::new(Children {
    next: 0,
    running: BTreeMap::new(),
});

fn children() -> MutexGuard<'static, Children> {
    CHILDREN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A child in the register. Dropped before its exit is known, it is killed.
pub(crate) struct Running {
    key: u64,
}

impl Running {
    /// Start `command`. The register is held for the start, so
    /// [`end_all`] never misses a child that has just been started.
    pub(crate) fn start(command: &mut Command) -> std::io::Result<Self> {
        let mut children = children();
        let child = command.spawn()?;
        let key = children.next;
        children.next += 1;
        children.running.insert(
            key,
            Entry {
                child,
                reaped: false,
            },
        );
        Ok(Self { key })
    }

    fn with<T>(&self, read: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        children().running.get_mut(&self.key).map(read)
    }

    pub(crate) fn stdout(&self) -> Option<ChildStdout> {
        self.with(|entry| entry.child.stdout.take()).flatten()
    }

    pub(crate) fn stderr(&self) -> Option<ChildStderr> {
        self.with(|entry| entry.child.stderr.take()).flatten()
    }

    /// The child's exit, or `None` while it runs.
    pub(crate) fn try_wait(&self) -> std::io::Result<Option<ExitStatus>> {
        self.with(|entry| {
            let status = entry.child.try_wait()?;
            entry.reaped |= status.is_some();
            Ok(status)
        })
        .unwrap_or(Ok(None))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        release(&CHILDREN, self.key, Entry::kill);
    }
}

/// End the child `key` and take it out of `register`. It is killed while it
/// is still registered, so [`end_all`] finds it there or finds it killed, and
/// it is waited for last, so its process id stays its own until then.
fn release(register: &Mutex<Children>, key: u64, kill: impl FnOnce(&mut Entry)) {
    let mut children = register.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = children.running.get_mut(&key) {
        if !entry.reaped {
            kill(entry);
        }
    }
    let entry = children.running.remove(&key);
    drop(children);
    if let Some(mut entry) = entry.filter(|entry| !entry.reaped) {
        std::thread::spawn(move || entry.child.wait());
    }
}

/// [`Command::output`] for a child that [`end_all`] can end.
pub(crate) fn output(command: &mut Command) -> std::io::Result<Output> {
    let child = Running::start(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?;
    let stderr = child.stderr();
    let diagnostics = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.map_or(Ok(0), |mut stderr| stderr.read_to_end(&mut bytes))?;
        Ok::<_, std::io::Error>(bytes)
    });
    let mut stdout = Vec::new();
    if let Some(mut pipe) = child.stdout() {
        pipe.read_to_end(&mut stdout)?;
    }
    let stderr = diagnostics
        .join()
        .map_err(|_| std::io::Error::other("the reader of its messages stopped"))??;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// The register, held closed until the process exits.
pub struct Ended {
    _held: MutexGuard<'static, Children>,
}

/// Kill every child in the register, for a process that exits next. Keep the
/// answer until the exit: while it lives, a thread that waits for one of
/// these children cannot go on, so it never takes the killed child for an
/// answer and ends the process with another verdict.
///
/// `None` when the register stays taken, such as by the start of a program
/// on a disk that does not answer. The exit must not wait for that.
#[must_use]
pub fn end_all() -> Option<Ended> {
    for _ in 0..20 {
        let mut children = match CHILDREN.try_lock() {
            Ok(children) => children,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        children.running.values_mut().for_each(Entry::kill);
        return Some(Ended { _held: children });
    }
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// `end_all` ends every child of a process, those of other tests too, so
    /// `a_git_that_never_answers_is_refused_by_the_guard_itself` in the
    /// command line's tests proves it on a real guard.
    #[test]
    fn output_is_the_answer_of_the_child() {
        let out = output(Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]));
        let out = out.unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(
            (out.stdout.as_slice(), out.stderr.as_slice()),
            (b"out\n".as_slice(), b"err\n".as_slice())
        );
    }

    #[test]
    fn a_child_nobody_waits_for_any_more_is_killed() {
        let child = Running::start(
            Command::new("sleep")
                .arg("600")
                .stdin(Stdio::null())
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut pipe = child.stdout().unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(child);
        // The pipe ends with the child. A child that lives on holds it for
        // ten minutes, which the test runner reports.
        assert_eq!(pipe.read_to_end(&mut Vec::new()).unwrap(), 0);
    }

    /// While a dropped child is killed, nobody can read the register without
    /// it. Taken out first, it would be missed by an `end_all` in between, and
    /// the process could exit before the kill.
    #[test]
    fn a_dropped_child_stays_in_the_register_until_it_is_killed() {
        let child = Command::new("sleep").arg("600").spawn().unwrap();
        let entry = Entry {
            child,
            reaped: false,
        };
        let register = Mutex::new(Children {
            next: 1,
            running: BTreeMap::from([(0, entry)]),
        });
        let mut missing = None;
        release(&register, 0, |entry| {
            entry.kill();
            let open = register.try_lock();
            missing = Some(open.is_ok_and(|children| !children.running.contains_key(&0)));
        });
        assert_eq!(missing, Some(false), "taken out before it was killed");
        assert!(register.lock().unwrap().running.is_empty());
    }
}
