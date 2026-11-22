use std::ffi::c_void;
use std::fs::File;
use std::path::Path;

/// A loaded library and the file its bytes were mapped from, held open while the handle lives.
#[derive(Debug)]
pub struct Library {
    handle: *mut c_void,
    _backing: File,
}

// SAFETY: the handle is a process-global module reference that is never released, and the OS symbol lookup is thread-safe.
unsafe impl Send for Library {}
// SAFETY: as for `Send`; the handle is never mutated after loading.
unsafe impl Sync for Library {}

#[cfg(unix)]
mod os {
    use std::ffi::{CStr, CString, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn last_error() -> String {
        // SAFETY: host-loader: dlerror returns null or a NUL-terminated message valid until the next dl call on this thread.
        let message = unsafe { libc::dlerror() };
        if message.is_null() {
            return "unknown dynamic loader error".into();
        }
        // SAFETY: host-loader: checked non-null above.
        unsafe { CStr::from_ptr(message) }
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn open(path: &Path) -> Result<*mut c_void, String> {
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "library path contains a NUL".to_string())?;
        // SAFETY: host-loader: `path` is a valid NUL-terminated string.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            Err(last_error())
        } else {
            Ok(handle)
        }
    }

    pub(super) fn symbol(handle: *mut c_void, name: &CStr) -> Result<*const (), String> {
        // SAFETY: host-loader: clearing the pending error state has no preconditions.
        unsafe { libc::dlerror() };
        // SAFETY: host-loader: `handle` came from dlopen and `name` is NUL-terminated.
        let address = unsafe { libc::dlsym(handle, name.as_ptr()) };
        if address.is_null() {
            Err(last_error())
        } else {
            Ok(address.cast_const().cast())
        }
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::{CStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };

    fn last_error() -> String {
        // SAFETY: host-loader: GetLastError has no preconditions.
        let code = unsafe { GetLastError() };
        std::io::Error::from_raw_os_error(code as i32).to_string()
    }

    pub(super) fn open(path: &Path) -> Result<*mut c_void, String> {
        // Dependent libraries resolve beside the library and in System32, never through the process's default search order.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        if wide[..wide.len() - 1].contains(&0) {
            return Err("library path contains a NUL".into());
        }
        // SAFETY: host-loader: `wide` is a NUL-terminated UTF-16 string and the reserved file handle is null.
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), flags) };
        if handle.is_null() {
            Err(last_error())
        } else {
            Ok(handle)
        }
    }

    pub(super) fn symbol(handle: *mut c_void, name: &CStr) -> Result<*const (), String> {
        // SAFETY: host-loader: `handle` came from LoadLibraryExW and `name` is NUL-terminated.
        match unsafe { GetProcAddress(handle, name.as_ptr().cast()) } {
            Some(address) => Ok(address as *const ()),
            None => Err(last_error()),
        }
    }
}

/// Loads `bytes`, the verified contents of the library `file` is open on at `path`.
/// On Unix the loader maps a private copy of exactly those bytes, sealed on Linux; Windows loads
/// the path while `file` denies writers and deleters.
pub fn open_verified(bytes: &[u8], file: File, path: &Path) -> Result<Library, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = (file, path);
        let backing = sealed_copy(bytes)?;
        let handle = os::open(Path::new(&format!("/proc/self/fd/{}", backing.as_raw_fd())))?;
        Ok(Library {
            handle,
            _backing: backing,
        })
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = (file, path);
        let (backing, copy) = private_copy(bytes)?;
        let handle = os::open(&copy);
        let removed = std::fs::remove_file(&copy);
        let handle = handle?;
        removed.map_err(|error| format!("cannot remove the verified library's copy: {error}"))?;
        Ok(Library {
            handle,
            _backing: backing,
        })
    }
    #[cfg(windows)]
    {
        // `file` denies writers and deleters, and it stays open as long as the handle does.
        let _ = bytes;
        let handle = os::open(&std::path::absolute(path).map_err(|error| error.to_string())?)?;
        Ok(Library {
            handle,
            _backing: file,
        })
    }
}

#[cfg(target_os = "linux")]
fn sealed_copy(bytes: &[u8]) -> Result<File, String> {
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
    use std::io::Write;
    let failed =
        |error: std::io::Error| format!("cannot seal a copy of the verified library: {error}");
    let mut copy = File::from(
        memfd_create(
            "wizzy-native-library",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )
        .map_err(|error| failed(error.into()))?,
    );
    copy.write_all(bytes).map_err(failed)?;
    fcntl_add_seals(
        &copy,
        SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
    )
    .map_err(|error| failed(error.into()))?;
    Ok(copy)
}

/// A new file only this user can read, holding `bytes`; another user can neither write it nor,
/// in a sticky or private temporary directory, replace it before it is loaded.
#[cfg(all(unix, not(target_os = "linux")))]
fn private_copy(bytes: &[u8]) -> Result<(File, std::path::PathBuf), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let failed = |error: std::io::Error| {
        format!("cannot write a private copy of the verified library: {error}")
    };
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "wizzy-native-library-{}-{started}-{}",
        std::process::id(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut copy = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(failed)?;
    copy.write_all(bytes).map_err(failed)?;
    copy.set_permissions(std::fs::Permissions::from_mode(0o400))
        .map_err(failed)?;
    Ok((copy, path))
}

impl Library {
    pub fn symbol(&self, name: &str) -> Result<*const (), String> {
        let name =
            std::ffi::CString::new(name).map_err(|_| "symbol name contains a NUL".to_string())?;
        os::symbol(self.handle, &name)
    }
}
