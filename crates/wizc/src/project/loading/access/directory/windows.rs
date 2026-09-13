use std::cmp::Ordering;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_MORE_DATA, ERROR_NO_MORE_FILES,
    GENERIC_READ, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_BOTH_DIR_INFO, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileAttributesW,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
};

use crate::compiler_control::{CompilerError, CompilerRequest, CompilerUsage};
use crate::project::{LoadError, join_path_with_request};

use super::super::super::LoadFailure;
use super::super::InvalidSource;
use super::{DiscoveryEntry, EntryError, PathKind};

const WORD_BYTES: usize = size_of::<u64>();
const NAME_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
const NAME_LENGTH_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
const ATTRIBUTES_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes);

struct Scratch {
    words: Vec<u64>,
    admitted_native_bytes: usize,
}

impl Scratch {
    fn new() -> Self {
        Self {
            words: Vec::new(),
            admitted_native_bytes: 0,
        }
    }

    fn grow(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let current_bytes = self.byte_len().ok_or_else(|| overflow(request))?;
        let initial_bytes = size_of::<FILE_ID_BOTH_DIR_INFO>()
            .checked_add(WORD_BYTES - 1)
            .and_then(|bytes| bytes.checked_div(WORD_BYTES))
            .and_then(|words| words.checked_mul(WORD_BYTES))
            .ok_or_else(|| overflow(request))?;
        let next_bytes = if current_bytes == 0 {
            initial_bytes
        } else {
            current_bytes
                .checked_mul(2)
                .ok_or_else(|| overflow(request))?
        };
        let next_words = next_bytes
            .checked_div(WORD_BYTES)
            .ok_or_else(|| overflow(request))?;
        let additional = next_words
            .checked_sub(self.words.len())
            .ok_or_else(|| overflow(request))?;
        let work = u64::try_from(next_bytes)
            .ok()
            .and_then(|work| work.checked_add(u64::from(current_bytes == 0)))
            .ok_or_else(|| overflow(request))?;
        let storage = u64::try_from(next_bytes - current_bytes).map_err(|_| overflow(request))?;
        request.control().charge(CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        })?;
        self.words
            .try_reserve_exact(additional)
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        self.words.resize(next_words, 0);
        request.poll()
    }

    fn admit_native_write(&mut self, request: &CompilerRequest) -> Result<u32, CompilerError> {
        let byte_len = self.byte_len().ok_or_else(|| overflow(request))?;
        let buffer_size = u32::try_from(byte_len).map_err(|_| overflow(request))?;
        let additional = byte_len
            .checked_sub(self.admitted_native_bytes)
            .ok_or_else(|| overflow(request))?;
        request.work(u64::try_from(additional).map_err(|_| overflow(request))?)?;
        self.admitted_native_bytes = byte_len;
        Ok(buffer_size)
    }

    fn byte_len(&self) -> Option<usize> {
        self.words.len().checked_mul(WORD_BYTES)
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.words.as_mut_ptr().cast()
    }

    fn bytes(&self) -> &[u8] {
        let length = self
            .byte_len()
            .expect("buffer byte length was checked before allocation");
        // SAFETY: Every u64 bit pattern is valid, so initialized u64 storage is readable as bytes.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast(), length) }
    }
}

pub(in crate::project) fn inspect_path(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathKind, EntryError> {
    let wide = wide_path(request, path)?;
    request.work(1)?;
    // SAFETY: `wide` is retained, initialized, and NUL terminated for the call.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    let error = (attributes == INVALID_FILE_ATTRIBUTES).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    Ok(kind_from_attributes(attributes))
}

pub(in crate::project) fn inspect_path_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathKind, EntryError> {
    let wide = wide_path(request, path)?;
    request.work(2)?;
    // SAFETY: `wide` is retained, initialized, and NUL terminated. The returned
    // owned handle is immediately transferred to `File` on success.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    let error = (handle == INVALID_HANDLE_VALUE).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    // SAFETY: `CreateFileW` returned a fresh valid owned handle.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let information = handle_information(request, &file)?;
    Ok(kind_from_attributes(information.dwFileAttributes))
}

pub(in crate::project) fn open_directory_nofollow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    let file = open_native(
        request,
        path,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?;
    let information = handle_information(request, &file)?;
    if kind_from_attributes(information.dwFileAttributes) != PathKind::Directory {
        return Err(EntryError::Io(std::io::ErrorKind::NotADirectory.into()));
    }
    Ok(cap_std::fs::Dir::from_std_file(file))
}

pub(in crate::project) fn open_directory_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    let file = open_native(
        request,
        path,
        FILE_FLAG_BACKUP_SEMANTICS,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?;
    let information = handle_information(request, &file)?;
    if kind_from_attributes(information.dwFileAttributes) != PathKind::Directory {
        return Err(EntryError::Io(std::io::ErrorKind::NotADirectory.into()));
    }
    Ok(cap_std::fs::Dir::from_std_file(file))
}

pub(in crate::project) fn open_file_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    open_native(
        request,
        path,
        FILE_FLAG_BACKUP_SEMANTICS,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )
    .map(cap_std::fs::File::from_std)
}

pub(in crate::project) fn open_file_nofollow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::File, EntryError> {
    let file = open_native(
        request,
        path,
        FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )?;
    let information = handle_information(request, &file)?;
    if kind_from_attributes(information.dwFileAttributes) != PathKind::Regular {
        return Err(EntryError::Io(std::io::ErrorKind::InvalidInput.into()));
    }
    Ok(cap_std::fs::File::from_std(file))
}

pub(in crate::project) fn file_is_regular(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<bool, EntryError> {
    let information = handle_information(request, file)?;
    Ok(kind_from_attributes(information.dwFileAttributes) == PathKind::Regular)
}

pub(in crate::project) fn canonical_file_path(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<PathBuf, EntryError> {
    let mut buffer = WideBuffer::new();
    loop {
        buffer.admit_native_write(request)?;
        request.work(1)?;
        let capacity = u32::try_from(buffer.units.len()).map_err(|_| overflow(request))?;
        // SAFETY: the handle remains borrowed. A nonempty buffer exposes initialized
        // u16 storage of exactly `capacity`; Windows accepts null for a zero-sized query.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                capacity,
                FILE_NAME_NORMALIZED,
            )
        };
        let error = (count == 0).then(std::io::Error::last_os_error);
        request.poll()?;
        if let Some(error) = error {
            return Err(EntryError::Io(error));
        }
        let count = usize::try_from(count).map_err(|_| overflow(request))?;
        if count >= buffer.units.len() {
            buffer.grow(request, count)?;
            continue;
        }
        return decoded_path(request, &buffer.units[..count]);
    }
}

fn open_native(
    request: &CompilerRequest,
    path: &Path,
    flags: u32,
    sharing: u32,
) -> Result<std::fs::File, EntryError> {
    let wide = wide_path(request, path)?;
    request.work(2)?;
    // SAFETY: `wide` is retained, initialized, and NUL terminated. The returned
    // owned handle is immediately transferred to `File` on success.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ,
            sharing,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    let error = (handle == INVALID_HANDLE_VALUE).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    // SAFETY: `CreateFileW` returned a fresh valid owned handle.
    Ok(unsafe { std::fs::File::from_raw_handle(handle) })
}

fn handle_information(
    request: &CompilerRequest,
    file: &(impl AsRawHandle + ?Sized),
) -> Result<BY_HANDLE_FILE_INFORMATION, EntryError> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    request.work(1)?;
    // SAFETY: the handle remains borrowed and `information` is writable for its full size.
    let succeeded = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
    let error = (succeeded == 0).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    Ok(information)
}

fn kind_from_attributes(attributes: u32) -> PathKind {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        PathKind::Symlink
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        PathKind::Directory
    } else if attributes & FILE_ATTRIBUTE_DEVICE != 0 {
        PathKind::Other
    } else {
        PathKind::Regular
    }
}

fn wide_path(request: &CompilerRequest, path: &Path) -> Result<Vec<u16>, CompilerError> {
    let units = path.as_os_str().encode_wide().count();
    let required = units.checked_add(1).ok_or_else(|| overflow(request))?;
    let bytes = required
        .checked_mul(size_of::<u16>())
        .ok_or_else(|| overflow(request))?;
    let work = u64::try_from(units)
        .ok()
        .and_then(|work| work.checked_mul(2))
        .and_then(|work| work.checked_add(2))
        .ok_or_else(|| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage: u64::try_from(bytes).map_err(|_| overflow(request))?,
        ..CompilerUsage::default()
    })?;
    let mut wide = Vec::new();
    wide.try_reserve_exact(required)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 {
            return Err(request.fail(CompilerError::Invalidated));
        }
        wide.push(unit);
    }
    wide.push(0);
    request.poll()?;
    Ok(wide)
}

struct WideBuffer {
    units: Vec<u16>,
    admitted_native_bytes: usize,
}

impl WideBuffer {
    fn new() -> Self {
        Self {
            units: Vec::new(),
            admitted_native_bytes: 0,
        }
    }

    fn grow(&mut self, request: &CompilerRequest, required: usize) -> Result<(), CompilerError> {
        let current = self.units.len();
        let next = required.max(current.checked_mul(2).ok_or_else(|| overflow(request))?);
        let additional = next.checked_sub(current).ok_or_else(|| overflow(request))?;
        let additional_bytes = additional
            .checked_mul(size_of::<u16>())
            .ok_or_else(|| overflow(request))?;
        let moved = current
            .checked_mul(size_of::<u16>())
            .ok_or_else(|| overflow(request))?;
        let work = additional_bytes
            .checked_add(moved)
            .and_then(|work| work.checked_add(usize::from(current == 0)))
            .ok_or_else(|| overflow(request))?;
        request.control().charge(CompilerUsage {
            work: u64::try_from(work).map_err(|_| overflow(request))?,
            storage: u64::try_from(additional_bytes).map_err(|_| overflow(request))?,
            ..CompilerUsage::default()
        })?;
        self.units
            .try_reserve_exact(additional)
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        self.units.resize(next, 0);
        request.poll()
    }

    fn admit_native_write(&mut self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let bytes = self
            .units
            .len()
            .checked_mul(size_of::<u16>())
            .ok_or_else(|| overflow(request))?;
        let additional = bytes
            .checked_sub(self.admitted_native_bytes)
            .ok_or_else(|| overflow(request))?;
        request.work(u64::try_from(additional).map_err(|_| overflow(request))?)?;
        self.admitted_native_bytes = bytes;
        Ok(())
    }

    fn as_mut_ptr(&mut self) -> *mut u16 {
        if self.units.is_empty() {
            std::ptr::null_mut()
        } else {
            self.units.as_mut_ptr()
        }
    }
}

fn decoded_path(request: &CompilerRequest, units: &[u16]) -> Result<PathBuf, EntryError> {
    request.work(u64::try_from(units.len()).map_err(|_| overflow(request))?)?;
    let mut utf8_bytes = 0usize;
    for decoded in char::decode_utf16(units.iter().copied()) {
        let character = decoded.map_err(|_| invalid_data())?;
        utf8_bytes = utf8_bytes
            .checked_add(character.len_utf8())
            .ok_or_else(|| overflow(request))?;
    }
    let capacity = utf8_bytes.max(4);
    let work = u64::try_from(units.len())
        .ok()
        .and_then(|work| work.checked_add(u64::try_from(utf8_bytes).ok()?))
        .and_then(|work| work.checked_add(1))
        .ok_or_else(|| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage: u64::try_from(capacity).map_err(|_| overflow(request))?,
        ..CompilerUsage::default()
    })?;
    let mut text = String::new();
    text.try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for decoded in char::decode_utf16(units.iter().copied()) {
        text.push(decoded.map_err(|_| invalid_data())?);
    }
    request.poll()?;
    crate::project::copy_path_with_request(request, Path::new(&text)).map_err(EntryError::Compiler)
}

pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    directory: &cap_std::fs::Dir,
    base: &Path,
    failure: LoadFailure,
    invalid: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll()?;
    let mut scratch = Scratch::new();
    scratch.grow(request)?;
    let mut information_class = FileIdBothDirectoryRestartInfo;
    let mut invalid_candidates = InvalidCandidates::default();

    loop {
        request.poll()?;
        let buffer_size = scratch.admit_native_write(request)?;
        // SAFETY: The handle stays borrowed, and initialized u64 storage accepts any output bits.
        let succeeded = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                information_class,
                scratch.as_mut_ptr(),
                buffer_size,
            )
        };
        let error = (succeeded == 0).then(std::io::Error::last_os_error);
        request.poll()?;

        if succeeded != 0 {
            information_class = FileIdBothDirectoryInfo;
            parse_batch(
                request,
                scratch.bytes(),
                base,
                invalid,
                &mut invalid_candidates,
                visit,
            )?;
            continue;
        }

        let error = error.expect("failed directory query has a captured OS error");
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_NO_MORE_FILES) => {
                return reject_invalid_candidates(request, base, failure, &invalid_candidates);
            }
            Some(ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER) => {
                scratch.grow(request)?;
            }
            _ => return Err(EntryError::Io(error)),
        }
    }
}

pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    directory: &cap_std::fs::Dir,
    base: &Path,
    failure: LoadFailure,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    request.poll()?;
    let mut scratch = Scratch::new();
    scratch.grow(request)?;
    let mut information_class = FileIdBothDirectoryRestartInfo;
    let mut invalid_candidates = InvalidCandidates::default();

    loop {
        request.poll()?;
        let buffer_size = scratch.admit_native_write(request)?;
        // SAFETY: The handle stays borrowed, and initialized u64 storage accepts any output bits.
        let succeeded = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                information_class,
                scratch.as_mut_ptr(),
                buffer_size,
            )
        };
        let error = (succeeded == 0).then(std::io::Error::last_os_error);
        request.poll()?;

        if succeeded != 0 {
            information_class = FileIdBothDirectoryInfo;
            parse_discovery_batch(
                request,
                scratch.bytes(),
                base,
                &mut invalid_candidates,
                visit,
            )?;
            continue;
        }

        let error = error.expect("failed directory query has a captured OS error");
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_NO_MORE_FILES) => {
                return reject_invalid_candidates(request, base, failure, &invalid_candidates);
            }
            Some(ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER) => scratch.grow(request)?,
            _ => return Err(EntryError::Io(error)),
        }
    }
}

fn parse_discovery_batch(
    request: &CompilerRequest,
    bytes: &[u8],
    base: &Path,
    invalid_candidates: &mut InvalidCandidates,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let mut offset = 0usize;
    loop {
        request.work(u64::try_from(NAME_OFFSET).map_err(|_| overflow(request))?)?;
        let header_end = offset.checked_add(NAME_OFFSET).ok_or_else(invalid_data)?;
        if header_end > bytes.len() {
            return Err(invalid_data());
        }
        let next = read_u32(bytes, offset).ok_or_else(invalid_data)? as usize;
        let attributes = read_u32(bytes, offset + ATTRIBUTES_OFFSET).ok_or_else(invalid_data)?;
        let name_bytes =
            read_u32(bytes, offset + NAME_LENGTH_OFFSET).ok_or_else(invalid_data)? as usize;
        if !name_bytes.is_multiple_of(size_of::<u16>()) {
            return Err(invalid_data());
        }
        let record_end = header_end
            .checked_add(name_bytes)
            .ok_or_else(invalid_data)?;
        if record_end > bytes.len() {
            return Err(invalid_data());
        }
        let next_offset = if next == 0 {
            None
        } else {
            if next < NAME_OFFSET + name_bytes {
                return Err(invalid_data());
            }
            let next_offset = offset.checked_add(next).ok_or_else(invalid_data)?;
            if next_offset > bytes.len() {
                return Err(invalid_data());
            }
            Some(next_offset)
        };
        request.work(u64::try_from(name_bytes).map_err(|_| overflow(request))?)?;
        let name = &bytes[header_end..record_end];

        if !is_dot_name(name) && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                let decoded = decoded_name(request, name)?;
                if !decoded.valid {
                    return Err(invalid_data());
                }
                let path = materialize_path(request, base, name, decoded.utf8_bytes)?;
                visit(DiscoveryEntry::Directory(path))?;
            } else if attributes & FILE_ATTRIBUTE_DEVICE == 0 && is_source_name(name) {
                let decoded = decoded_name(request, name)?;
                if decoded.valid {
                    let path = materialize_path(request, base, name, decoded.utf8_bytes)?;
                    visit(DiscoveryEntry::Source(path))?;
                } else {
                    invalid_candidates.push(request, name, decoded.utf8_bytes)?;
                }
            }
        }

        let Some(next_offset) = next_offset else {
            return Ok(());
        };
        offset = next_offset;
    }
}

fn is_dot_name(name: &[u8]) -> bool {
    matches!(name, [b'.', 0] | [b'.', 0, b'.', 0])
}

fn parse_batch(
    request: &CompilerRequest,
    bytes: &[u8],
    base: &Path,
    invalid: InvalidSource,
    invalid_candidates: &mut InvalidCandidates,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    let mut offset = 0usize;
    loop {
        request.work(u64::try_from(NAME_OFFSET).map_err(|_| overflow(request))?)?;
        let header_end = offset.checked_add(NAME_OFFSET).ok_or_else(invalid_data)?;
        if header_end > bytes.len() {
            return Err(invalid_data());
        }
        let next = read_u32(bytes, offset).ok_or_else(invalid_data)? as usize;
        let name_bytes =
            read_u32(bytes, offset + NAME_LENGTH_OFFSET).ok_or_else(invalid_data)? as usize;
        if !name_bytes.is_multiple_of(size_of::<u16>()) {
            return Err(invalid_data());
        }
        let record_end = header_end
            .checked_add(name_bytes)
            .ok_or_else(invalid_data)?;
        if record_end > bytes.len() {
            return Err(invalid_data());
        }
        let next_offset = if next == 0 {
            None
        } else {
            if next < NAME_OFFSET + name_bytes {
                return Err(invalid_data());
            }
            let next_offset = offset.checked_add(next).ok_or_else(invalid_data)?;
            if next_offset > bytes.len() {
                return Err(invalid_data());
            }
            Some(next_offset)
        };
        request.work(u64::try_from(name_bytes).map_err(|_| overflow(request))?)?;
        let name = &bytes[header_end..record_end];

        if is_source_name(name) {
            let decoded = decoded_name(request, name)?;
            if decoded.valid {
                let path = materialize_path(request, base, name, decoded.utf8_bytes)?;
                visit(path)?;
            } else if matches!(invalid, InvalidSource::Reject) {
                invalid_candidates.push(request, name, decoded.utf8_bytes)?;
            }
        }

        let Some(next_offset) = next_offset else {
            return Ok(());
        };
        offset = next_offset;
    }
}

#[derive(Clone, Copy)]
struct DecodedName {
    utf8_bytes: usize,
    valid: bool,
}

struct InvalidCandidate {
    name: Vec<u8>,
}

#[derive(Default)]
struct InvalidCandidates {
    names: Vec<InvalidCandidate>,
    capacity: u64,
    key_bytes: u64,
}

impl InvalidCandidates {
    fn push(
        &mut self,
        request: &CompilerRequest,
        name: &[u8],
        utf8_bytes: usize,
    ) -> Result<(), CompilerError> {
        let candidate_key_bytes = u64::try_from(name.len())
            .ok()
            .and_then(|bytes| bytes.checked_add(u64::try_from(utf8_bytes).ok()?))
            .ok_or_else(|| overflow(request))?;
        let key_bytes = self
            .key_bytes
            .checked_add(candidate_key_bytes)
            .ok_or_else(|| overflow(request))?;
        let required = self
            .names
            .len()
            .checked_add(1)
            .ok_or_else(|| overflow(request))?;
        request.work(1 + u64::from(self.names.is_empty()))?;
        request.reserve_vec(&mut self.names, &mut self.capacity, required)?;
        let candidate = copy_invalid_candidate(request, name)?;
        self.names.push(candidate);
        self.key_bytes = key_bytes;
        request.poll()
    }

    fn canonical(
        &self,
        request: &CompilerRequest,
    ) -> Result<Option<&InvalidCandidate>, CompilerError> {
        let count = u64::try_from(self.names.len()).map_err(|_| overflow(request))?;
        request.sort(count, self.key_bytes)?;
        Ok(self
            .names
            .iter()
            .min_by(|left, right| compare_invalid_names(&left.name, &right.name)))
    }
}

fn copy_invalid_candidate(
    request: &CompilerRequest,
    name: &[u8],
) -> Result<InvalidCandidate, CompilerError> {
    let capacity = name.len().max(4);
    let work = u64::try_from(name.len())
        .ok()
        .and_then(|work| work.checked_add(1))
        .ok_or_else(|| overflow(request))?;
    let storage = u64::try_from(capacity).map_err(|_| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    })?;
    let mut copied = Vec::new();
    copied
        .try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    copied.extend_from_slice(name);
    request.poll()?;
    Ok(InvalidCandidate { name: copied })
}

fn compare_invalid_names(left: &[u8], right: &[u8]) -> Ordering {
    // The Windows file-key order is primary; raw UTF-16 breaks its ties.
    file_key_name(left)
        .cmp(file_key_name(right))
        .then_with(|| wide_units(left).cmp(wide_units(right)))
}

fn file_key_name(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(wide_units(bytes))
        .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER))
        .map(|character| character.to_ascii_lowercase())
}

fn reject_invalid_candidates(
    request: &CompilerRequest,
    base: &Path,
    failure: LoadFailure,
    candidates: &InvalidCandidates,
) -> Result<(), EntryError> {
    let Some(candidate) = candidates.canonical(request)? else {
        return Ok(());
    };
    let decoded = decoded_name(request, &candidate.name)?;
    let path = materialize_path(request, base, &candidate.name, decoded.utf8_bytes)?;
    Err(EntryError::Compiler(failure.resolve(
        request,
        LoadError::invalid_module_path_with_control(request.control(), &path),
    )))
}

fn decoded_name(request: &CompilerRequest, name: &[u8]) -> Result<DecodedName, CompilerError> {
    let unit_count = name.len() / size_of::<u16>();
    request.work(u64::try_from(unit_count).map_err(|_| overflow(request))?)?;
    let mut utf8_bytes = 0usize;
    let mut valid = true;
    for decoded in char::decode_utf16(wide_units(name)) {
        let character = match decoded {
            Ok(character) => character,
            Err(_) => {
                valid = false;
                char::REPLACEMENT_CHARACTER
            }
        };
        utf8_bytes = utf8_bytes
            .checked_add(character.len_utf8())
            .ok_or_else(|| overflow(request))?;
    }
    Ok(DecodedName { utf8_bytes, valid })
}

fn materialize_path(
    request: &CompilerRequest,
    base: &Path,
    name: &[u8],
    utf8_bytes: usize,
) -> Result<PathBuf, CompilerError> {
    let unit_count = name.len() / size_of::<u16>();
    let capacity = utf8_bytes.max(4);
    let work = u64::try_from(unit_count)
        .ok()
        .and_then(|units| units.checked_add(u64::try_from(utf8_bytes).ok()?))
        .and_then(|work| work.checked_add(1))
        .ok_or_else(|| overflow(request))?;
    let storage = u64::try_from(capacity).map_err(|_| overflow(request))?;
    request.control().charge(CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    })?;
    let mut text = String::new();
    text.try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for decoded in char::decode_utf16(wide_units(name)) {
        text.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    request.poll()?;
    join_path_with_request(request, base, Path::new(&text))
}

fn is_source_name(name: &[u8]) -> bool {
    let units = name.len() / size_of::<u16>();
    units > 4
        && read_u16(name, units - 4) == Some(b'.' as u16)
        && read_u16(name, units - 3) == Some(b'w' as u16)
        && read_u16(name, units - 2) == Some(b'z' as u16)
        && read_u16(name, units - 1) == Some(b'i' as u16)
}

fn wide_units(bytes: &[u8]) -> impl Iterator<Item = u16> + Clone + '_ {
    bytes
        .chunks_exact(size_of::<u16>())
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
}

fn read_u16(bytes: &[u8], index: usize) -> Option<u16> {
    let offset = index.checked_mul(size_of::<u16>())?;
    let value = bytes.get(offset..offset + size_of::<u16>())?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset + size_of::<u32>())?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn invalid_data() -> EntryError {
    EntryError::Io(std::io::Error::from_raw_os_error(ERROR_INVALID_DATA as i32))
}

fn overflow(request: &CompilerRequest) -> CompilerError {
    request.fail(request.control().budget_error())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use cap_std::ambient_authority;

    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerProfile};

    static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        path: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let fixture = Self::single();
            fs::write(fixture.path.join(format!("{}.wzi", "long".repeat(48))), "").unwrap();
            fs::write(fixture.path.join("astral_🧙.wzi"), "").unwrap();
            fixture
        }

        fn single() -> Self {
            let fixture = Self::empty();
            fs::write(fixture.path.join("short.wzi"), "").unwrap();
            fs::write(fixture.path.join("ignored.txt"), "").unwrap();
            fixture
        }

        fn empty() -> Self {
            let id = FIXTURE_ID.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::current_dir()
                .unwrap()
                .join("target")
                .join(format!(
                    "windows-directory-enumeration-{}-{id}",
                    std::process::id()
                ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn open(&self) -> cap_std::fs::Dir {
            cap_std::fs::Dir::open_ambient_dir(&self.path, ambient_authority()).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).unwrap();
        }
    }

    fn request(work: u64, storage: u64) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    fn grow_and_admit_twice(
        request: &CompilerRequest,
        scratch: &mut Scratch,
    ) -> Result<(), CompilerError> {
        scratch.grow(request)?;
        scratch.admit_native_write(request)?;
        scratch.admit_native_write(request)?;
        scratch.grow(request)?;
        scratch.admit_native_write(request)?;
        Ok(())
    }

    #[test]
    fn native_retry_admits_only_the_evolving_high_water() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut scratch = Scratch::new();
        grow_and_admit_twice(&measured, &mut scratch).unwrap();
        let usage = measured.usage();
        let bytes = u64::try_from(scratch.byte_len().unwrap()).unwrap();
        assert_eq!(usage.work, bytes.checked_mul(5).unwrap() / 2 + 1);
        assert_eq!(usage.storage, bytes);
        measured.try_publish().unwrap();

        let exact = request(usage.work, usage.storage);
        grow_and_admit_twice(&exact, &mut Scratch::new()).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let limited = request(usage.work - 1, usage.storage);
        let error = grow_and_admit_twice(&limited, &mut Scratch::new()).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(limited.poll(), Err(error));
    }

    #[test]
    fn entry_creation_order_does_not_change_the_directory_bill() {
        let forward = Fixture::empty();
        let reverse = Fixture::empty();
        let short = "short";
        let long = "l".repeat(240);
        fs::write(forward.path.join(short), "").unwrap();
        fs::write(forward.path.join(&long), "").unwrap();
        fs::write(reverse.path.join(&long), "").unwrap();
        fs::write(reverse.path.join(short), "").unwrap();

        let forward_request = CompilerRequest::new(CompilerProfile::default());
        for_each_path(
            &forward_request,
            &forward.open(),
            &forward.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| panic!("a non-source entry reached the visitor"),
        )
        .unwrap();
        let usage = forward_request.usage();
        forward_request.try_publish().unwrap();

        let reverse_request = CompilerRequest::new(CompilerProfile::default());
        for_each_path(
            &reverse_request,
            &reverse.open(),
            &reverse.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| panic!("a non-source entry reached the visitor"),
        )
        .unwrap();
        assert_eq!(reverse_request.usage(), usage);
        reverse_request.try_publish().unwrap();
    }

    #[test]
    fn native_batch_packing_does_not_change_the_record_bill() {
        let short: Vec<u16> = "short".encode_utf16().collect();
        let long: Vec<u16> = "l".repeat(240).encode_utf16().collect();

        let together = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = InvalidCandidates::default();
        parse_batch(
            &together,
            &batch(&[&short, &long]),
            Path::new("src"),
            InvalidSource::Reject,
            &mut candidates,
            &mut |_| panic!("a non-source entry reached the visitor"),
        )
        .unwrap();
        let usage = together.usage();
        together.try_publish().unwrap();

        let separate = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = InvalidCandidates::default();
        for name in [&short[..], &long[..]] {
            parse_batch(
                &separate,
                &batch(&[name]),
                Path::new("src"),
                InvalidSource::Reject,
                &mut candidates,
                &mut |_| panic!("a non-source entry reached the visitor"),
            )
            .unwrap();
        }
        assert_eq!(separate.usage(), usage);
        separate.try_publish().unwrap();
    }

    #[test]
    fn native_enumeration_grows_and_preserves_unicode_names() {
        let fixture = Fixture::new();
        let opened = fixture.open();
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut paths = Vec::new();
        for_each_path(
            &request,
            &opened,
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |path| {
                paths.push(path);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(paths.len(), 3);
        assert!(paths.contains(&fixture.path.join("short.wzi")));
        assert!(paths.contains(&fixture.path.join("astral_🧙.wzi")));
        assert!(paths.iter().any(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("longlonglong")
        }));
        request.try_publish().unwrap();
    }

    #[test]
    fn native_ill_formed_source_names_do_not_alias_lossy_unicode() {
        let fixture = Fixture::single();
        let invalid_name =
            OsString::from_wide(&[0xd800, b'.' as u16, b'w' as u16, b'z' as u16, b'i' as u16]);
        fs::write(fixture.path.join(invalid_name), "").unwrap();
        fs::write(fixture.path.join("�.wzi"), "").unwrap();

        let skipped = CompilerRequest::new(CompilerProfile::default());
        let mut skipped_paths = Vec::new();
        for_each_path(
            &skipped,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Skip,
            &mut |path| {
                skipped_paths.push(path);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(skipped_paths.len(), 2);
        assert!(skipped_paths.contains(&fixture.path.join("short.wzi")));
        assert!(skipped_paths.contains(&fixture.path.join("�.wzi")));
        skipped.try_publish().unwrap();

        let rejected = CompilerRequest::new(CompilerProfile::default());
        let mut rejected_paths = Vec::new();
        let result = for_each_path(
            &rejected,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |path| {
                rejected_paths.push(path);
                Ok(())
            },
        );
        assert_eq!(rejected_paths.len(), 2);
        let Err(EntryError::Compiler(CompilerError::Load(error))) = result else {
            panic!("ill-formed source did not use invalid-module-path")
        };
        assert_eq!(error.code, "invalid-module-path");
        assert!(error.path.ends_with("�.wzi"));
        assert_eq!(rejected.poll(), Err(CompilerError::Load(error.clone())));
        assert_eq!(rejected.try_publish(), Err(CompilerError::Load(error)));
    }

    #[test]
    fn native_enumeration_has_exact_limits_and_prepays_abnormal_retirement() {
        let fixture = Fixture::single();
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut measured_count = 0;
        for_each_path(
            &measured,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| {
                measured_count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(measured_count, 1);
        let usage = measured.usage();

        let exact = request(usage.work, usage.storage);
        let mut exact_count = 0;
        for_each_path(
            &exact,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| {
                exact_count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(exact_count, 1);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let error = for_each_path(
                &limited,
                &fixture.open(),
                &fixture.path,
                LoadFailure::Stop,
                InvalidSource::Reject,
                &mut |_| Ok(()),
            )
            .unwrap_err();
            let EntryError::Compiler(error) = error else {
                panic!("limit refusal was not a compiler error")
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let cancel = cancelled.cancel_handle();
        let mut cancelled_count = 0;
        let result = for_each_path(
            &cancelled,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| {
                cancelled_count += 1;
                assert!(cancel.cancel());
                cancelled.poll()?;
                Ok(())
            },
        );
        assert_eq!(cancelled_count, 1);
        let Err(EntryError::Compiler(error)) = result else {
            panic!("callback cancellation was not propagated")
        };
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(cancelled.poll(), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let invalidated = CompilerRequest::new(CompilerProfile::default());
        let mut invalidated_count = 0;
        let result = for_each_path(
            &invalidated,
            &fixture.open(),
            &fixture.path,
            LoadFailure::Stop,
            InvalidSource::Reject,
            &mut |_| {
                invalidated_count += 1;
                Err(invalidated.fail(CompilerError::Invalidated))
            },
        );
        assert_eq!(invalidated_count, 1);
        let Err(EntryError::Compiler(error)) = result else {
            panic!("callback invalidation was not propagated")
        };
        assert_eq!(error, CompilerError::Invalidated);
        assert_eq!(invalidated.poll(), Err(CompilerError::Invalidated));
        assert_eq!(invalidated.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn parser_filters_exact_extensions_and_handles_astral_utf16() {
        let not_source: Vec<u16> = "ignored.txt".encode_utf16().collect();
        let dot_file: Vec<u16> = ".wzi".encode_utf16().collect();
        let wrong_case: Vec<u16> = "wrong.WZI".encode_utf16().collect();
        let source: Vec<u16> = "astral_🧙.wzi".encode_utf16().collect();
        let batch = batch(&[&not_source, &dot_file, &wrong_case, &source]);
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut paths = Vec::new();
        let mut invalid_candidates = InvalidCandidates::default();
        assert!(matches!(
            parse_batch(
                &request,
                &batch,
                Path::new("src"),
                InvalidSource::Reject,
                &mut invalid_candidates,
                &mut |path| {
                    paths.push(path);
                    Ok(())
                },
            ),
            Ok(())
        ));
        assert_eq!(paths, [PathBuf::from("src/astral_🧙.wzi")]);
        assert!(invalid_candidates.names.is_empty());
    }

    #[test]
    fn invalid_utf16_keeps_skip_and_reject_semantics_distinct() {
        let name = [0xd800, b'.' as u16, b'w' as u16, b'z' as u16, b'i' as u16];
        let batch = batch(&[&name]);
        let skipped = CompilerRequest::new(CompilerProfile::default());
        let mut visits = 0;
        let mut skipped_candidates = InvalidCandidates::default();
        assert!(matches!(
            parse_batch(
                &skipped,
                &batch,
                Path::new("src"),
                InvalidSource::Skip,
                &mut skipped_candidates,
                &mut |_| {
                    visits += 1;
                    Ok(())
                },
            ),
            Ok(())
        ));
        assert_eq!(visits, 0);
        assert!(skipped_candidates.names.is_empty());
        skipped.try_publish().unwrap();

        let rejected = CompilerRequest::new(CompilerProfile::default());
        let mut rejected_candidates = InvalidCandidates::default();
        assert!(matches!(
            parse_batch(
                &rejected,
                &batch,
                Path::new("src"),
                InvalidSource::Reject,
                &mut rejected_candidates,
                &mut |_| panic!("an invalid name must not reach the path visitor"),
            ),
            Ok(())
        ));
        let result = reject_invalid_candidates(
            &rejected,
            Path::new("src"),
            LoadFailure::Stop,
            &rejected_candidates,
        );
        let Err(EntryError::Compiler(error)) = result else {
            panic!("invalid UTF-16 did not become a compiler error")
        };
        let CompilerError::Load(load) = &error else {
            panic!("invalid UTF-16 did not use the module-path boundary")
        };
        assert_eq!(load.code, "invalid-module-path");
        assert!(load.path.ends_with("�.wzi"));
        assert_eq!(rejected.poll(), Err(error.clone()));
        assert_eq!(rejected.try_publish(), Err(error));
    }

    #[test]
    fn invalid_utf16_selection_is_stable_across_enumeration_order() {
        let upper = [
            b'A' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ];
        let lower = [
            b'a' as u16,
            0xd801,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ];
        let later = [
            b'b' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ];
        let mut outcomes = Vec::new();
        for names in [
            [&later[..], &lower[..], &upper[..]],
            [&upper[..], &lower[..], &later[..]],
        ] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let mut candidates = InvalidCandidates::default();
            for name in names {
                let bytes = batch(&[name]);
                assert!(matches!(
                    parse_batch(
                        &request,
                        &bytes,
                        Path::new("src"),
                        InvalidSource::Reject,
                        &mut candidates,
                        &mut |_| panic!("invalid names do not reach the visitor"),
                    ),
                    Ok(())
                ));
            }
            let result = reject_invalid_candidates(
                &request,
                Path::new("src"),
                LoadFailure::Stop,
                &candidates,
            );
            let Err(EntryError::Compiler(error @ CompilerError::Load(_))) = result else {
                panic!("candidate did not use the invalid-module-path boundary")
            };
            outcomes.push((error, request.usage()));
        }
        assert_eq!(outcomes[0], outcomes[1]);
        let CompilerError::Load(error) = &outcomes[0].0 else {
            unreachable!()
        };
        assert!(error.path.ends_with("A�.wzi"));

        let dotted_i = wide_bytes(&[
            '\u{130}' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ]);
        let zed = wide_bytes(&[
            b'z' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ]);
        assert_eq!(compare_invalid_names(&dotted_i, &zed), Ordering::Greater);
    }

    #[test]
    fn invalid_candidate_collection_has_exact_abnormal_boundaries() {
        let later = wide_bytes(&[
            b'b' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ]);
        let earlier = wide_bytes(&[
            b'a' as u16,
            0xd800,
            b'.' as u16,
            b'w' as u16,
            b'z' as u16,
            b'i' as u16,
        ]);

        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = InvalidCandidates::default();
        collect_invalid_candidate(&measured, &mut candidates, &later).unwrap();
        collect_invalid_candidate(&measured, &mut candidates, &earlier).unwrap();
        assert_eq!(
            candidates.canonical(&measured).unwrap().unwrap().name,
            earlier
        );
        let usage = measured.usage();

        let exact = request(usage.work, usage.storage);
        let mut candidates = InvalidCandidates::default();
        collect_invalid_candidate(&exact, &mut candidates, &later).unwrap();
        collect_invalid_candidate(&exact, &mut candidates, &earlier).unwrap();
        assert_eq!(candidates.canonical(&exact).unwrap().unwrap().name, earlier);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limited in [
            request(usage.work - 1, usage.storage),
            request(usage.work, usage.storage - 1),
        ] {
            let mut candidates = InvalidCandidates::default();
            let result = (|| {
                collect_invalid_candidate(&limited, &mut candidates, &later)?;
                collect_invalid_candidate(&limited, &mut candidates, &earlier)?;
                candidates.canonical(&limited)?;
                Ok::<_, CompilerError>(())
            })();
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(!candidates.names.is_empty());
            assert_eq!(candidates.names[0].name, later);
            if candidates.names.len() == 2 {
                assert_eq!(candidates.names[1].name, earlier);
            }
            assert_eq!(limited.poll(), Err(error.clone()));
            assert_eq!(limited.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let mut candidates = InvalidCandidates::default();
        collect_invalid_candidate(&cancelled, &mut candidates, &later).unwrap();
        collect_invalid_candidate(&cancelled, &mut candidates, &earlier).unwrap();
        assert!(cancelled.cancel_handle().cancel());
        let Err(error) = candidates.canonical(&cancelled) else {
            panic!("cancelled selection succeeded")
        };
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(candidates.names.len(), 2);
        assert_eq!(candidates.names[0].name, later);
        assert_eq!(candidates.names[1].name, earlier);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn parser_rejects_truncation_odd_names_and_invalid_offsets() {
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_invalid(&request, vec![0; NAME_OFFSET - 1]);

        let source: Vec<u16> = "a.wzi".encode_utf16().collect();
        let mut odd = batch(&[&source]);
        write_u32(&mut odd, NAME_LENGTH_OFFSET, 1);
        assert_invalid(&request, odd);

        let mut truncated = batch(&[&source]);
        write_u32(&mut truncated, NAME_LENGTH_OFFSET, u32::MAX);
        assert_invalid(&request, truncated);

        let mut overlapping = batch(&[&source]);
        write_u32(&mut overlapping, 0, 1);
        assert_invalid(&request, overlapping);

        let mut outside = batch(&[&source]);
        write_u32(&mut outside, 0, u32::MAX);
        assert_invalid(&request, outside);
    }

    #[test]
    fn callback_error_stops_before_a_later_record() {
        let source: Vec<u16> = "a.wzi".encode_utf16().collect();
        let mut bytes = batch(&[&source]);
        let next = bytes.len() as u32;
        write_u32(&mut bytes, 0, next);
        bytes.push(0);
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut invalid_candidates = InvalidCandidates::default();
        let result = parse_batch(
            &request,
            &bytes,
            Path::new("src"),
            InvalidSource::Reject,
            &mut invalid_candidates,
            &mut |_| Err(request.fail(CompilerError::Invalidated)),
        );
        assert!(matches!(
            result,
            Err(EntryError::Compiler(CompilerError::Invalidated))
        ));
    }

    fn assert_invalid(request: &CompilerRequest, bytes: Vec<u8>) {
        let mut invalid_candidates = InvalidCandidates::default();
        let result = parse_batch(
            request,
            &bytes,
            Path::new("src"),
            InvalidSource::Reject,
            &mut invalid_candidates,
            &mut |_| Ok(()),
        );
        let Err(EntryError::Io(error)) = result else {
            panic!("malformed record was accepted")
        };
        assert_eq!(error.raw_os_error(), Some(ERROR_INVALID_DATA as i32));
    }

    fn collect_invalid_candidate(
        request: &CompilerRequest,
        candidates: &mut InvalidCandidates,
        name: &[u8],
    ) -> Result<(), CompilerError> {
        let decoded = decoded_name(request, name)?;
        assert!(!decoded.valid);
        candidates.push(request, name, decoded.utf8_bytes)
    }

    fn batch(names: &[&[u16]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let start = bytes.len();
            let unaligned = NAME_OFFSET + size_of_val(*name);
            let record_bytes = unaligned.next_multiple_of(WORD_BYTES);
            bytes.resize(start + record_bytes, 0);
            if index + 1 < names.len() {
                write_u32(&mut bytes, start, record_bytes as u32);
            }
            write_u32(
                &mut bytes,
                start + NAME_LENGTH_OFFSET,
                size_of_val(*name) as u32,
            );
            for (unit, output) in name
                .iter()
                .zip(bytes[start + NAME_OFFSET..start + unaligned].chunks_exact_mut(2))
            {
                output.copy_from_slice(&unit.to_le_bytes());
            }
        }
        bytes
    }

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + size_of::<u32>()].copy_from_slice(&value.to_le_bytes());
    }

    fn wide_bytes(units: &[u16]) -> Vec<u8> {
        units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
    }
}
