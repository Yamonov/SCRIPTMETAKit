//! Serialize a script and its history as a single operation. A successful
//! atomic rename changes the inode, so a lock on the original alone is not
//! sufficient for a second engine in the same process.
#[cfg(unix)]
use crate::ScriptMetaKitError;
use crate::ScriptMetaKitResult;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
};

static ACTIVE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static AVAILABLE: Condvar = Condvar::new();

pub(super) struct EditGuard {
    key: PathBuf,
    #[cfg(unix)]
    source: Option<fs::File>,
}

impl EditGuard {
    pub(super) fn acquire(path: &Path) -> ScriptMetaKitResult<Self> {
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        while active.contains(&key) {
            active = AVAILABLE.wait(active).unwrap_or_else(|e| e.into_inner());
        }
        active.insert(key.clone());
        drop(active);
        let guard = Self {
            key,
            #[cfg(unix)]
            source: None,
        };
        #[cfg(unix)]
        {
            // Also coordinate with cooperating Kit processes. A waiting
            // writer must check the new pathname after a previous rename.
            let mut guard = guard;
            guard.source = lock_current_file(path).map_err(|e| ScriptMetaKitError::Io {
                path: path.to_owned(),
                message: e.to_string(),
            })?;
            Ok(guard)
        }
        #[cfg(not(unix))]
        Ok(guard)
    }
}

#[cfg(unix)]
fn lock_current_file(path: &Path) -> std::io::Result<Option<fs::File>> {
    use std::os::unix::fs::MetadataExt;
    loop {
        match fs::metadata(path) {
            Ok(info) if !info.is_file() => {
                return Err(std::io::Error::other("expected a regular script file"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = match options.open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let opened = file.metadata()?;
        if !opened.is_file() {
            return Err(std::io::Error::other("expected a regular script file"));
        }
        // Do not pin a Swift worker behind an external editor indefinitely.
        file.try_lock().map_err(std::io::Error::from)?;
        let current = fs::metadata(path)?;
        if opened.dev() == current.dev() && opened.ino() == current.ino() {
            return Ok(Some(file));
        }
    }
}

impl Drop for EditGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        drop(self.source.take());
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
        AVAILABLE.notify_all();
    }
}
