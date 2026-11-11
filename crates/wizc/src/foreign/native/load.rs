use std::ffi::c_void;
use std::fs::File;
use std::path::Path;

#[derive(Debug)]
pub struct Library {
    handle: *mut c_void,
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
        let flags = if path.is_absolute() {
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        } else {
            LOAD_LIBRARY_SEARCH_SYSTEM32
        };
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

pub fn open(path: &Path) -> Result<Library, String> {
    Ok(Library {
        handle: os::open(path)?,
    })
}

/// Loads the file `file` is open on, so the bytes hashed through it are the bytes mapped.
pub fn open_file(file: &File, path: &Path) -> Result<Library, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = path;
        open(Path::new(&format!("/proc/self/fd/{}", file.as_raw_fd())))
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::fd::AsRawFd;
        let _ = path;
        open(Path::new(&format!("/dev/fd/{}", file.as_raw_fd())))
    }
    #[cfg(windows)]
    {
        // The caller keeps `file` open with no write or delete sharing until this returns.
        let _ = file;
        open(&std::path::absolute(path).map_err(|error| error.to_string())?)
    }
}

impl Library {
    pub fn symbol(&self, name: &str) -> Result<*const (), String> {
        let name =
            std::ffi::CString::new(name).map_err(|_| "symbol name contains a NUL".to_string())?;
        os::symbol(self.handle, &name)
    }
}

#[cfg(test)]
mod tests {
    use super::super::shapes::{Returns, Value, call};
    use super::*;

    #[cfg(target_os = "linux")]
    const RUNTIME: (&str, &str) = ("libc.so.6", "strlen");
    #[cfg(target_os = "macos")]
    const RUNTIME: (&str, &str) = ("libSystem.B.dylib", "strlen");
    #[cfg(windows)]
    const RUNTIME: (&str, &str) = ("kernel32.dll", "GetTickCount64");

    #[test]
    #[cfg_attr(miri, ignore)]
    fn the_host_runtime_opens_and_a_found_symbol_is_callable() {
        let library = open(Path::new(RUNTIME.0)).unwrap();
        let code = library.symbol(RUNTIME.1).unwrap();
        #[cfg(windows)]
        {
            // SAFETY: host-loader: GetTickCount64 takes no arguments and returns a 64-bit integer.
            let value = unsafe { call(code, &[], Returns::I) }.unwrap();
            assert!(matches!(value, Value::I(ticks) if ticks > 0));
        }
        #[cfg(not(windows))]
        {
            use super::super::shapes::Arg;
            use std::ffi::CString;

            let text = CString::new("wizzy").unwrap();
            // SAFETY: host-loader: strlen takes one pointer and returns a size.
            let value = unsafe { call(code, &[Arg::I(text.as_ptr() as u64)], Returns::I) }.unwrap();
            assert_eq!(value, Value::I(5));
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_missing_library_or_symbol_is_an_error() {
        assert!(open(Path::new("wizzy-no-such-library")).is_err());
        let library = open(Path::new(RUNTIME.0)).unwrap();
        assert!(library.symbol("wizzy_no_such_symbol").is_err());
        assert!(library.symbol("with\0nul").is_err());
    }
}
