use std::ffi::c_void;
use std::fs::File;
use std::path::Path;

use crate::diagnostics::io_reason;

/// A loaded library and the file its bytes were mapped from, held open while the handle lives.
#[derive(Debug)]
pub struct Library {
    handle: *mut c_void,
    _backing: File,
    /// The names of the private copy this process alone created and loaded, the identity a symbol's image is held to.
    #[cfg(all(unix, not(target_os = "linux")))]
    copy: [std::ffi::CString; 2],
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

    /// Whether `address` lies in the object `handle` names, compared by its link map, not its path.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pub(super) fn owns(handle: *mut c_void, address: *const ()) -> bool {
        // glibc's `RTLD_DL_LINKMAP`: `dladdr1` also reports the link map of the object holding the address.
        const RTLD_DL_LINKMAP: libc::c_int = 2;
        let mut own: *mut c_void = std::ptr::null_mut();
        // SAFETY: host-loader: `handle` came from dlopen, and RTLD_DI_LINKMAP writes one pointer to `own`.
        if unsafe { libc::dlinfo(handle, libc::RTLD_DI_LINKMAP, (&raw mut own).cast()) } != 0 {
            return false;
        }
        // SAFETY: host-loader: an all-zero `Dl_info` is a valid value for dladdr1 to overwrite.
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        let mut holder: *mut c_void = std::ptr::null_mut();
        // SAFETY: host-loader: `info` and `holder` are live, and the address is only looked up, never read.
        let found = unsafe {
            libc::dladdr1(
                address.cast(),
                &raw mut info,
                &raw mut holder,
                RTLD_DL_LINKMAP,
            )
        };
        found != 0 && !own.is_null() && holder == own
    }

    /// Whether `address` lies in the image loaded from the private copy: the loader names the image holding it by one of the copy's names.
    #[cfg(not(target_os = "linux"))]
    pub(super) fn owns(copy: &[CString; 2], address: *const ()) -> bool {
        // SAFETY: host-loader: an all-zero `Dl_info` is a valid value for dladdr to overwrite.
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        // SAFETY: host-loader: `info` is live, and the address is only looked up, never read.
        if unsafe { libc::dladdr(address.cast(), &raw mut info) } == 0 || info.dli_fname.is_null() {
            return false;
        }
        // SAFETY: host-loader: `dli_fname` is the NUL-terminated name the loader holds for a loaded image.
        let holder = unsafe { CStr::from_ptr(info.dli_fname) };
        copy.iter().any(|name| name.as_c_str() == holder)
    }

    /// A Linux target without glibc's `dladdr1` has no way to show which object holds a symbol, so none is shown to.
    #[cfg(all(target_os = "linux", not(target_env = "gnu")))]
    pub(super) fn owns(_handle: *mut c_void, _address: *const ()) -> bool {
        false
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::{CStr, OsString, c_void};
    use std::fs::File;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use std::ptr;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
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

    /// Whether `address` lies in the module `handle` names; a forwarded export resolves into another module.
    pub(super) fn owns(handle: *mut c_void, address: *const ()) -> bool {
        let mut holder = ptr::null_mut();
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: host-loader: with FROM_ADDRESS the name argument is the address to look up, and UNCHANGED_REFCOUNT takes no reference.
        let found = unsafe { GetModuleHandleExW(flags, address.cast(), &raw mut holder) };
        found != 0 && holder == handle
    }

    /// The name the file system holds for an open file, every junction and symbolic link on the way resolved.
    pub(super) fn real_path(file: &File) -> std::io::Result<PathBuf> {
        let mut units = vec![0; 512];
        loop {
            let capacity = u32::try_from(units.len()).unwrap_or(u32::MAX);
            // SAFETY: host-loader: the handle is open and `units` has at least `capacity` writable units.
            let count = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    units.as_mut_ptr(),
                    capacity,
                    FILE_NAME_NORMALIZED,
                )
            } as usize;
            if count == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if count < units.len() {
                units.truncate(count);
                return Ok(PathBuf::from(OsString::from_wide(&units)));
            }
            units.resize(count + 1, 0);
        }
    }
}

/// Where the file system holds `file`, opened at `relative` under `root`, unless it holds it at exactly that
/// spelling: any other path may pass through a junction or symbolic link, which could be retargeted before Windows
/// loads the library by its path. The comparison is exact because a directory can be case-sensitive, where a
/// differently cased name is another entry. The place is given under the root when it lies there.
#[cfg(windows)]
pub fn redirected(
    root: &Path,
    relative: &Path,
    file: &File,
) -> std::io::Result<Option<std::path::PathBuf>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    let root = os::real_path(&root)?;
    let real = os::real_path(file)?;
    let mut expected = root.clone();
    expected.extend(relative.components());
    if real == expected {
        return Ok(None);
    }
    Ok(Some(match real.strip_prefix(&root) {
        Ok(inside) => inside.to_path_buf(),
        Err(_) => real,
    }))
}

/// Loads `bytes`, the verified contents of the library `file` is open on at `path`.
/// On Unix the loader maps a private copy of exactly those bytes, sealed on Linux; Windows loads
/// the path, which `redirected` found reaches `file` directly, while `file` denies writers and deleters.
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
        use std::os::unix::ffi::OsStrExt;
        let _ = (file, path);
        let (backing, copy) = private_copy(bytes)?;
        let named = |path: &Path| {
            std::ffi::CString::new(path.as_os_str().as_bytes())
                .map_err(|_| "library path contains a NUL".to_string())
        };
        let names = std::fs::canonicalize(&copy)
            .map_err(|error| {
                format!(
                    "cannot resolve the verified library's copy: {}",
                    io_reason(&error)
                )
            })
            .and_then(|real| Ok([named(&copy)?, named(&real)?]));
        let handle = names.and_then(|names| Ok((os::open(&copy)?, names)));
        let removed = std::fs::remove_file(&copy);
        let (handle, names) = handle?;
        removed.map_err(|error| {
            format!(
                "cannot remove the verified library's copy: {}",
                io_reason(&error)
            )
        })?;
        Ok(Library {
            handle,
            _backing: backing,
            copy: names,
        })
    }
    #[cfg(windows)]
    {
        // `file` denies writers and deleters, and it stays open as long as the handle does.
        let _ = bytes;
        let handle =
            os::open(&std::path::absolute(path).map_err(|error| io_reason(&error).to_string())?)?;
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
    let failed = |error: std::io::Error| {
        format!(
            "cannot seal a copy of the verified library: {}",
            io_reason(&error)
        )
    };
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
        format!(
            "cannot write a private copy of the verified library: {}",
            io_reason(&error)
        )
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

    /// Whether the library itself defines what lies at `address`, rather than a library it links.
    pub fn owns(&self, address: *const ()) -> bool {
        #[cfg(all(unix, not(target_os = "linux")))]
        let loaded = &self.copy;
        #[cfg(not(all(unix, not(target_os = "linux"))))]
        let loaded = self.handle;
        os::owns(loaded, address)
    }
}
