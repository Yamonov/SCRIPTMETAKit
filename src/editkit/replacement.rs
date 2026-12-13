//! Platform-specific file replacement and the shared pre-commit checks.
use super::*;

#[derive(Debug)]
pub(super) enum AtomicWriteError {
    BeforeCommit(std::io::Error),
    #[cfg(not(windows))]
    DurabilityAfterCommit(std::io::Error),
}

impl AtomicWriteError {
    pub(super) fn is_committed(&self) -> bool {
        #[cfg(not(windows))]
        {
            matches!(self, Self::DurabilityAfterCommit(_))
        }
        #[cfg(windows)]
        {
            false
        }
    }
}

impl std::fmt::Display for AtomicWriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BeforeCommit(error) => error.fmt(formatter),
            #[cfg(not(windows))]
            Self::DurabilityAfterCommit(error) => write!(
                formatter,
                "file replacement succeeded, but directory durability sync failed: {error}"
            ),
        }
    }
}

impl From<std::io::Error> for AtomicWriteError {
    fn from(error: std::io::Error) -> Self {
        Self::BeforeCommit(error)
    }
}

pub(super) fn replacement_target_path(path: &Path) -> std::io::Result<Cow<'_, Path>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(path).map(Cow::Owned),
        Ok(_) => Ok(Cow::Borrowed(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Cow::Borrowed(path)),
        Err(error) => Err(error),
    }
}

pub(super) fn write_bytes_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), AtomicWriteError> {
    let mut stage = stage_raw(path, bytes)?;
    if path.exists() {
        copy_replacement_metadata(path, &stage.path)?;
    }
    replace_file(&stage.path, path)?;
    stage.disarm();
    Ok(())
}

pub(super) fn stage_bytes(path: &Path, bytes: &[u8]) -> ScriptMetaKitResult<TemporaryEditFile> {
    let staged = || stage_raw(&replacement_target_path(path)?, bytes);
    staged().map_err(|error| ScriptMetaKitError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}

/// Both encoded scripts and compiled OSA output must be fully staged
/// before the final conflict check. Never discard a backup after rename.
pub(super) fn commit_script(
    path: &Path,
    mut stage: TemporaryEditFile,
    initial: &str,
    options: Option<&ScriptMetaBackupOptions>,
    reason: ScriptMetaBackupReason,
) -> ScriptMetaKitResult<Option<ScriptMetaBackupRecord>> {
    let io_error = |error: std::io::Error| ScriptMetaKitError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    };
    let destination = replacement_target_path(path).map_err(io_error)?;
    copy_replacement_metadata(&destination, &stage.path).map_err(io_error)?;
    let backup = options
        .map(|opts| create_locked(path, opts, reason, Some(initial)))
        .transpose()?;
    let discard = || {
        if let (Some(opts), Some(record)) = (options, backup.as_ref()) {
            remove_scriptmeta_backup_if_possible(path, opts, record);
        }
    };
    ensure_script_file_writable(path)
        .and_then(|()| ensure_file_fingerprint(path, initial))
        .inspect_err(|_| discard())?;
    if let Err(error) = replace_file(&stage.path, &destination) {
        if !error.is_committed() {
            discard();
        }
        return Err(ScriptMetaKitError::Io {
            path: path.to_owned(),
            message: error.to_string(),
        });
    }
    stage.disarm();
    Ok(backup)
}

fn stage_raw(path: &Path, bytes: &[u8]) -> std::io::Result<TemporaryEditFile> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default(),
        Uuid::new_v4()
    ));
    let mut file = File::create_new(&temp_path)?;
    let stage = TemporaryEditFile::new(temp_path);
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(stage)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn copy_replacement_metadata(source_path: &Path, target_path: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source_path.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "source path contains a null byte",
        )
    })?;
    let target = CString::new(target_path.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path contains a null byte",
        )
    })?;
    // SAFETY: both paths are valid, null-terminated C strings that remain alive
    // for the duration of copyfile. A null state is explicitly permitted.
    let result = unsafe {
        libc::copyfile(
            source.as_ptr(),
            target.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    fs::set_permissions(target_path, fs::metadata(source_path)?.permissions())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn copy_replacement_metadata(source_path: &Path, target_path: &Path) -> std::io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW},
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl,
            PROTECTED_DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED,
            UNPROTECTED_DACL_SECURITY_INFORMATION,
        },
        Storage::FileSystem::GetVolumeInformationByHandleW,
        System::SystemServices::FILE_PERSISTENT_ACLS,
    };

    let source_file = fs::File::open(source_path)?;
    fs::set_permissions(target_path, source_file.metadata()?.permissions())?;
    let mut volume_flags = 0;
    // SAFETY: source_file owns a live handle and volume_flags is writable.
    if unsafe {
        GetVolumeInformationByHandleW(
            source_file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut volume_flags,
            std::ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    if volume_flags & FILE_PERSISTENT_ACLS == 0 {
        return Ok(());
    }

    struct Descriptor(*mut std::ffi::c_void);
    impl Drop for Descriptor {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: GetNamedSecurityInfoW allocates this descriptor with LocalAlloc.
                unsafe { LocalFree(self.0) };
            }
        }
    }
    let source = source_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let target = target_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut descriptor = Descriptor(std::ptr::null_mut());
    let mut dacl = std::ptr::null_mut();
    // SAFETY: paths and outputs remain live. The descriptor guard owns the returned allocation.
    let error = unsafe {
        GetNamedSecurityInfoW(
            source.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor.0,
        )
    };
    if error != 0 {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: descriptor is the live self-relative security descriptor returned by Windows.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let protection = if control & SE_DACL_PROTECTED != 0 {
        PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        UNPROTECTED_DACL_SECURITY_INFORMATION
    };
    // SAFETY: dacl borrows descriptor, which outlives this synchronous call.
    let error = unsafe {
        SetNamedSecurityInfoW(
            target.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | protection,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null_mut(),
        )
    };
    if error != 0 {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn copy_replacement_metadata(source_path: &Path, target_path: &Path) -> std::io::Result<()> {
    fs::set_permissions(target_path, fs::metadata(source_path)?.permissions())
}

pub(super) struct TemporaryEditFile {
    path: PathBuf,
    cleanup: bool,
}

impl TemporaryEditFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            cleanup: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.cleanup = false;
    }
}

impl Drop for TemporaryEditFile {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(not(windows))]
fn replace_file(temp_path: &Path, target_path: &Path) -> Result<(), AtomicWriteError> {
    fs::rename(temp_path, target_path).map_err(AtomicWriteError::BeforeCommit)?;
    #[cfg(test)]
    if TEST_DIRECTORY_SYNC_FAILURE.with(|path| path.borrow().as_deref() == Some(target_path)) {
        return Err(AtomicWriteError::DurabilityAfterCommit(
            std::io::Error::other("injected directory sync failure"),
        ));
    }
    let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
    let sync_result = fs::File::open(parent).and_then(|directory| directory.sync_all());
    sync_result.map_err(AtomicWriteError::DurabilityAfterCommit)
}

#[cfg(all(test, not(windows)))]
thread_local! {
    pub(super) static TEST_DIRECTORY_SYNC_FAILURE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn replace_file(temp_path: &Path, target_path: &Path) -> Result<(), AtomicWriteError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let temp_path_wide = temp_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let target_path_wide = target_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: the UTF-16 buffers are null-terminated and remain alive for the
    // duration of the call. MoveFileExW does not retain the pointers.
    let moved = unsafe {
        MoveFileExW(
            temp_path_wide.as_ptr(),
            target_path_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        return Err(AtomicWriteError::BeforeCommit(
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}
