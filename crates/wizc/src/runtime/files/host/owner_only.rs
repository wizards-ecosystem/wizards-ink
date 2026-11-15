//! Creating a file only its owner can open, protected from its first instant ([ADR-0139]).

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::{Component, Path};

use cap_std::fs::Dir;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError,
    UNICODE_STRING,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid, GetTokenInformation,
    InitializeAcl, InitializeSecurityDescriptor, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

/// Creates `path` below `dir`, failing if it exists, with a protected DACL holding one entry: the caller, full control.
pub(super) fn create(dir: &Dir, path: &str) -> io::Result<std::fs::File> {
    let (parent, leaf) = split(path)?;
    let parent = match parent {
        Some(parent) => dir.open_dir(parent)?,
        None => dir.try_clone()?,
    };
    let mut user = token_user()?;
    let mut acl = owner_acl(&mut user)?;
    // SAFETY: an all-zero SECURITY_DESCRIPTOR is the state `InitializeSecurityDescriptor` expects.
    let mut descriptor: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let descriptor_ptr = (&raw mut descriptor).cast::<c_void>();
    // SAFETY: `descriptor` and `acl` outlive every call, and `acl` is an initialized ACL.
    unsafe {
        check(InitializeSecurityDescriptor(
            descriptor_ptr,
            SECURITY_DESCRIPTOR_REVISION,
        ))?;
        check(SetSecurityDescriptorDacl(
            descriptor_ptr,
            1,
            acl.as_mut_ptr().cast::<ACL>(),
            0,
        ))?;
        check(SetSecurityDescriptorControl(
            descriptor_ptr,
            SE_DACL_PROTECTED,
            SE_DACL_PROTECTED,
        ))?;
    }
    let mut name: Vec<u16> = leaf.encode_wide().collect();
    let length = u16::try_from(name.len() * 2)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the file name is too long"))?;
    let object_name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &raw const object_name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: &raw const descriptor,
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut file: HANDLE = std::ptr::null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer names a value that lives across the call, and `RootDirectory` is open.
    let status = unsafe {
        NtCreateFile(
            &raw mut file,
            FILE_GENERIC_WRITE,
            &raw const attributes,
            &raw mut status_block,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: a pure translation of a status code.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: the call returned a new handle this value now owns.
    Ok(unsafe { std::fs::File::from_raw_handle(file) })
}

/// The native call takes the leaf verbatim: a colon would name a stream of another file, and Win32 cannot reopen a trailing dot or space.
fn split(path: &str) -> io::Result<(Option<&Path>, &std::ffi::OsStr)> {
    let path = Path::new(path);
    let Some(Component::Normal(leaf)) = path.components().next_back() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a file name is required",
        ));
    };
    if leaf
        .to_str()
        .is_none_or(|name| name.contains(':') || name.ends_with(['.', ' ']))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a private file name cannot hold `:` or end in a dot or a space",
        ));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    Ok((parent, leaf))
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The `TOKEN_USER` of this process, in a buffer aligned for it.
fn token_user() -> io::Result<Vec<u64>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` is a valid out-pointer.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) })?;
    let mut needed = 0;
    // SAFETY: a null buffer of length zero asks only for the size.
    unsafe {
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &raw mut needed);
    }
    let sized = io::Error::last_os_error();
    if sized.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
        // SAFETY: `token` was opened above.
        unsafe { CloseHandle(token) };
        return Err(sized);
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: the buffer holds `needed` bytes and `token` is open.
    let read = check(unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast::<c_void>(),
            needed,
            &raw mut needed,
        )
    });
    // SAFETY: `token` was opened above.
    unsafe { CloseHandle(token) };
    read.map(|()| buffer)
}

/// An ACL of one allow entry: full control for the user in `token`.
fn owner_acl(token: &mut [u64]) -> io::Result<Vec<u32>> {
    // SAFETY: `token` holds the TOKEN_USER `token_user` filled.
    let sid = unsafe { (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: the SID lives in the token buffer.
    let sid_length = unsafe { GetLengthSid(sid) } as usize;
    let size = (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>() + sid_length)
        .next_multiple_of(4);
    let mut acl = vec![0u32; size / 4];
    // SAFETY: `acl` holds `size` bytes, enough for the header and one entry for `sid`.
    unsafe {
        check(InitializeAcl(
            acl.as_mut_ptr().cast::<ACL>(),
            size as u32,
            ACL_REVISION,
        ))?;
        check(AddAccessAllowedAce(
            acl.as_mut_ptr().cast::<ACL>(),
            ACL_REVISION,
            FILE_ALL_ACCESS,
            sid,
        ))?;
    }
    Ok(acl)
}
