use std::cmp::Ordering;
use std::ffi::OsString;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_MORE_DATA, ERROR_NO_MORE_FILES,
    GENERIC_READ, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, FileIdBothDirectoryInfo,
    FileIdBothDirectoryRestartInfo, GetFileAttributesW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, INVALID_FILE_ATTRIBUTES,
    OPEN_EXISTING,
};

use crate::compiler_control::{CompilerError, CompilerRequest, CompilerUsage};
use crate::project::loading::LoadFailureMode;
use crate::project::loading::access::InvalidSource;
use crate::project::paths::overflow;
use crate::project::{LoadError, join_path_with_request};

use super::{DiscoveryEntry, EntryError, PathKind};

const WORD_BYTES: usize = size_of::<u64>();
const NAME_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
const NAME_LENGTH_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
const ATTRIBUTES_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes);
// A directory record keeps a reparse point's tag in its extended attribute size.
const REPARSE_TAG_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, EaSize);
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
const REPARSE_TAG_AF_UNIX: u32 = 0x8000_0023;
const REPARSE_TAG_LX_FIFO: u32 = 0x8000_0024;
const REPARSE_TAG_LX_CHR: u32 = 0x8000_0025;
const REPARSE_TAG_LX_BLK: u32 = 0x8000_0026;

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
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return inspect_handle(
            request,
            path,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        );
    }
    Ok(kind_from_attributes(attributes, 0))
}

pub(in crate::project) fn inspect_path_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<PathKind, EntryError> {
    inspect_handle(request, path, FILE_FLAG_BACKUP_SEMANTICS)
}

fn inspect_handle(
    request: &CompilerRequest,
    path: &Path,
    flags: u32,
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
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    handle_kind(request, &file)
}

pub(in crate::project) fn open_directory_nofollow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    open_directory(
        request,
        path,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
    )
}

pub(in crate::project) fn open_directory_follow(
    request: &CompilerRequest,
    path: &Path,
) -> Result<cap_std::fs::Dir, EntryError> {
    open_directory(request, path, FILE_FLAG_BACKUP_SEMANTICS)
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
    if handle_kind(request, &file)? != PathKind::Regular {
        return Err(EntryError::Io(std::io::ErrorKind::InvalidInput.into()));
    }
    Ok(cap_std::fs::File::from_std(file))
}

pub(in crate::project) fn file_is_regular(
    request: &CompilerRequest,
    file: &cap_std::fs::File,
) -> Result<bool, EntryError> {
    Ok(handle_kind(request, file)? == PathKind::Regular)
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

pub(in crate::project::loading::access) fn for_each_path(
    request: &CompilerRequest,
    directory: &cap_std::fs::Dir,
    base: &Path,
    failure: LoadFailureMode,
    invalid_source: InvalidSource,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    for_each_batch(
        request,
        directory,
        base,
        failure,
        |bytes, invalid_candidates| {
            parse_batch(
                request,
                bytes,
                base,
                invalid_source,
                invalid_candidates,
                visit,
            )
        },
    )
}

pub(in crate::project) fn for_each_discovery_entry(
    request: &CompilerRequest,
    directory: &cap_std::fs::Dir,
    base: &Path,
    failure: LoadFailureMode,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    for_each_batch(
        request,
        directory,
        base,
        failure,
        |bytes, invalid_candidates| {
            parse_discovery_batch(request, bytes, base, invalid_candidates, visit)
        },
    )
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
    file_key_name(left)
        .cmp(file_key_name(right))
        .then_with(|| wide_units(left).cmp(wide_units(right)))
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

fn kind_from_attributes(attributes: u32, reparse_tag: u32) -> PathKind {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        if reparse_tag & REPARSE_TAG_NAME_SURROGATE != 0 {
            return PathKind::Symlink;
        }
        if matches!(
            reparse_tag,
            REPARSE_TAG_APPEXECLINK
                | REPARSE_TAG_AF_UNIX
                | REPARSE_TAG_LX_FIFO
                | REPARSE_TAG_LX_CHR
                | REPARSE_TAG_LX_BLK
        ) {
            return PathKind::Other;
        }
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        PathKind::Directory
    } else if attributes & FILE_ATTRIBUTE_DEVICE != 0 {
        PathKind::Other
    } else {
        PathKind::Regular
    }
}

fn handle_kind(
    request: &CompilerRequest,
    file: &(impl AsRawHandle + ?Sized),
) -> Result<PathKind, EntryError> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    request.work(1)?;
    // SAFETY: the handle remains borrowed and `information` is writable for its full size.
    let succeeded =
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut information) };
    let error = (succeeded == 0).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    let attributes = information.dwFileAttributes;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(kind_from_attributes(attributes, 0));
    }
    Ok(kind_from_attributes(
        attributes,
        handle_reparse_tag(request, file)?,
    ))
}

// FAT fails this query, so only a file with the reparse attribute makes it.
fn handle_reparse_tag(
    request: &CompilerRequest,
    file: &(impl AsRawHandle + ?Sized),
) -> Result<u32, EntryError> {
    let mut information = FILE_ATTRIBUTE_TAG_INFO::default();
    request.work(1)?;
    // SAFETY: the handle remains borrowed and `information` is writable for its full size.
    let succeeded = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut information).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    let error = (succeeded == 0).then(std::io::Error::last_os_error);
    request.poll()?;
    if let Some(error) = error {
        return Err(EntryError::Io(error));
    }
    Ok(information.ReparseTag)
}

fn open_directory(
    request: &CompilerRequest,
    path: &Path,
    flags: u32,
) -> Result<cap_std::fs::Dir, EntryError> {
    let file = open_native(request, path, flags, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
    if handle_kind(request, &file)? != PathKind::Directory {
        return Err(EntryError::Io(std::io::ErrorKind::NotADirectory.into()));
    }
    Ok(cap_std::fs::Dir::from_std_file(file))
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

fn for_each_batch(
    request: &CompilerRequest,
    directory: &cap_std::fs::Dir,
    base: &Path,
    failure: LoadFailureMode,
    mut parse: impl FnMut(&[u8], &mut InvalidCandidates) -> Result<(), EntryError>,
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
            parse(scratch.bytes(), &mut invalid_candidates)?;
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

fn parse_batch(
    request: &CompilerRequest,
    bytes: &[u8],
    base: &Path,
    invalid_source: InvalidSource,
    invalid_candidates: &mut InvalidCandidates,
    visit: &mut dyn FnMut(PathBuf) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    for_each_record(request, bytes, |name, _| {
        if is_source_name(name) {
            let decoded = decoded_name(request, name)?;
            if decoded.valid {
                let path = materialize_path(request, base, name, decoded.utf8_bytes)?;
                visit(path)?;
            } else if matches!(invalid_source, InvalidSource::Reject) {
                invalid_candidates.push(request, name, decoded.utf8_bytes)?;
            }
        }
        Ok(())
    })
}

fn parse_discovery_batch(
    request: &CompilerRequest,
    bytes: &[u8],
    base: &Path,
    invalid_candidates: &mut InvalidCandidates,
    visit: &mut dyn FnMut(DiscoveryEntry) -> Result<(), CompilerError>,
) -> Result<(), EntryError> {
    for_each_record(request, bytes, |name, kind| {
        if is_dot_name(name) {
            return Ok(());
        }
        if kind == PathKind::Directory {
            let decoded = decoded_name(request, name)?;
            let path = if decoded.valid {
                materialize_path(request, base, name, decoded.utf8_bytes)?
            } else {
                materialize_ill_formed_path(request, base, name, decoded.utf8_bytes)?
            };
            visit(DiscoveryEntry::Directory(path))?;
        } else if kind == PathKind::Regular && is_source_name(name) {
            let decoded = decoded_name(request, name)?;
            if decoded.valid {
                let path = materialize_path(request, base, name, decoded.utf8_bytes)?;
                visit(DiscoveryEntry::Source(path))?;
            } else {
                invalid_candidates.push(request, name, decoded.utf8_bytes)?;
            }
        }
        Ok(())
    })
}

fn file_key_name(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(wide_units(bytes))
        .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER))
        .map(|character| character.to_ascii_lowercase())
}

fn wide_units(bytes: &[u8]) -> impl Iterator<Item = u16> + Clone + '_ {
    bytes
        .chunks_exact(size_of::<u16>())
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
}

fn invalid_data() -> EntryError {
    EntryError::Io(std::io::Error::from_raw_os_error(ERROR_INVALID_DATA as i32))
}

fn reject_invalid_candidates(
    request: &CompilerRequest,
    base: &Path,
    failure: LoadFailureMode,
    candidates: &InvalidCandidates,
) -> Result<(), EntryError> {
    let Some(candidate) = candidates.canonical(request)? else {
        return Ok(());
    };
    let decoded = decoded_name(request, &candidate.name)?;
    let path = materialize_path(request, base, &candidate.name, decoded.utf8_bytes)?;
    Err(EntryError::Compiler(failure.resolve(
        request.control(),
        LoadError::invalid_module_path_in(request.control(), &path),
    )))
}

fn for_each_record(
    request: &CompilerRequest,
    bytes: &[u8],
    mut visit: impl FnMut(&[u8], PathKind) -> Result<(), EntryError>,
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
        let reparse_tag = read_u32(bytes, offset + REPARSE_TAG_OFFSET).ok_or_else(invalid_data)?;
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
        visit(
            &bytes[header_end..record_end],
            kind_from_attributes(attributes, reparse_tag),
        )?;

        let Some(next_offset) = next_offset else {
            return Ok(());
        };
        offset = next_offset;
    }
}

fn is_source_name(name: &[u8]) -> bool {
    let units = name.len() / size_of::<u16>();
    units > 4
        && read_u16(name, units - 4) == Some(u16::from(b'.'))
        && read_u16(name, units - 3) == Some(u16::from(b'w'))
        && read_u16(name, units - 2) == Some(u16::from(b'z'))
        && read_u16(name, units - 1) == Some(u16::from(b'i'))
}

fn decoded_name(request: &CompilerRequest, name: &[u8]) -> Result<DecodedName, CompilerError> {
    let unit_count = name.len() / size_of::<u16>();
    request.work(u64::try_from(unit_count).map_err(|_| overflow(request))?)?;
    let mut utf8_bytes = 0usize;
    let mut valid = true;
    for decoded in char::decode_utf16(wide_units(name)) {
        let character = decoded.unwrap_or_else(|_| {
            valid = false;
            char::REPLACEMENT_CHARACTER
        });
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
    let capacity = charge_name_copy(request, name, utf8_bytes)?;
    let mut text = String::new();
    text.try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for decoded in char::decode_utf16(wide_units(name)) {
        text.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    request.poll()?;
    join_path_with_request(request, base, Path::new(&text))
}

fn materialize_ill_formed_path(
    request: &CompilerRequest,
    base: &Path,
    name: &[u8],
    utf8_bytes: usize,
) -> Result<PathBuf, CompilerError> {
    let capacity = charge_name_copy(request, name, utf8_bytes)?;
    let mut text = OsString::new();
    text.try_reserve_exact(capacity)
        .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    for decoded in char::decode_utf16(wide_units(name)) {
        match decoded {
            Ok(character) => text.push(character.encode_utf8(&mut [0; 4])),
            Err(unpaired) => text.push(OsString::from_wide(&[unpaired.unpaired_surrogate()])),
        }
    }
    request.poll()?;
    join_path_with_request(request, base, Path::new(&text))
}

fn charge_name_copy(
    request: &CompilerRequest,
    name: &[u8],
    utf8_bytes: usize,
) -> Result<usize, CompilerError> {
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
    Ok(capacity)
}

fn is_dot_name(name: &[u8]) -> bool {
    matches!(name, [b'.', 0] | [b'.', 0, b'.', 0])
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset + size_of::<u32>())?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn read_u16(bytes: &[u8], index: usize) -> Option<u16> {
    let offset = index.checked_mul(size_of::<u16>())?;
    let value = bytes.get(offset..offset + size_of::<u16>())?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}

#[cfg(test)]
mod tests;
