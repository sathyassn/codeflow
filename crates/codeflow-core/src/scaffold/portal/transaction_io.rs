//! The portal's transaction I/O: the shared contained tree
//! ([`crate::contained`]) with errors in the scaffold's terms.

use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io;
use std::ops::Deref;
use std::path::Path;

use crate::contained::Tree;
use crate::scaffold::ScaffoldError;

pub(super) struct PortalIo {
    tree: Tree,
    #[cfg(test)]
    attempts: std::cell::RefCell<Vec<MutationAttempt>>,
}

#[cfg(test)]
#[derive(Debug)]
pub(super) enum MutationAttempt {
    Write(String),
    RemoveFile(String),
    RemoveDirectory(String),
    CreateDirectory(String),
    Rename(String, String),
    OpenOrCreateLock(String),
}

impl Deref for PortalIo {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.tree.path()
    }
}

impl AsRef<Path> for PortalIo {
    fn as_ref(&self) -> &Path {
        self.tree.path()
    }
}

impl PortalIo {
    pub(super) fn open(root: &Path) -> Result<Self, ScaffoldError> {
        let tree = Tree::open(root).map_err(|e| ScaffoldError::io(root, e))?;
        Ok(Self {
            tree,
            #[cfg(test)]
            attempts: std::cell::RefCell::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn take_mutation_attempts(&self) -> Vec<MutationAttempt> {
        self.attempts.take()
    }

    fn fail(&self, relative: &str) -> impl FnOnce(io::Error) -> ScaffoldError + '_ {
        let path = self.tree.path().join(relative);
        move |e| ScaffoldError::io(path, e)
    }

    pub(super) fn read(&self, relative: &str, maximum: u64) -> io::Result<Vec<u8>> {
        self.tree.read(relative, maximum)
    }

    pub(super) fn metadata(&self, relative: &str) -> io::Result<Metadata> {
        self.tree.metadata(relative)
    }

    pub(super) fn inspect(&self, relative: &str) -> Result<Option<Metadata>, ScaffoldError> {
        match self.tree.metadata(relative) {
            Ok(metadata) => Ok(Some(metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(self.fail(relative)(error)),
        }
    }

    pub(super) fn write(&self, relative: &str, bytes: &[u8]) -> Result<(), ScaffoldError> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::Write(relative.into()));
        self.tree
            .write(relative, bytes)
            .map_err(self.fail(relative))
    }

    pub(super) fn remove(&self, relative: &str) -> Result<(), ScaffoldError> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::RemoveFile(relative.into()));
        self.tree.remove(relative).map_err(self.fail(relative))
    }

    pub(super) fn remove_empty(&self, relative: &str) -> io::Result<()> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::RemoveDirectory(relative.into()));
        self.tree.remove_empty(relative)
    }

    pub(super) fn mkdir(&self, relative: &str) -> Result<(), ScaffoldError> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::CreateDirectory(relative.into()));
        self.tree.mkdir(relative).map_err(self.fail(relative))
    }

    pub(super) fn rename(&self, from: &str, to: &str) -> Result<(), ScaffoldError> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::Rename(from.into(), to.into()));
        self.tree.rename(from, to).map_err(self.fail(from))
    }

    pub(super) fn entries(&self, relative: &str, maximum: usize) -> io::Result<Vec<OsString>> {
        self.tree.entries(relative, maximum)
    }

    /// Open, creating if needed, a lock file with read access only, so a
    /// second process's open never fails with a Windows sharing violation
    /// and reaches the OS lock instead.
    pub(super) fn lock_file(&self, relative: &str) -> io::Result<File> {
        #[cfg(test)]
        self.attempts
            .borrow_mut()
            .push(MutationAttempt::OpenOrCreateLock(relative.into()));
        self.tree.create_read_only(relative)
    }
}
