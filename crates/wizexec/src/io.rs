use std::fmt;

pub mod identity;

/// A failure the toolchain itself raises as an `io::Error`; a diagnostic shows its words as written.
#[derive(Debug)]
pub struct Raised(String);

impl fmt::Display for Raised {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Raised {}

pub fn raised(kind: std::io::ErrorKind, words: impl Into<String>) -> std::io::Error {
    std::io::Error::new(kind, Raised(words.into()))
}

/// A file's bytes as its text: bytes that are not UTF-8 are `not UTF-8` on every host.
pub fn utf8(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes).map_err(|_| raised(std::io::ErrorKind::InvalidData, "not UTF-8"))
}

/// A host failure as a diagnostic names it: by its kind, never by the host's own message, which differs by system and language.
pub fn io_reason(error: &std::io::Error) -> IoReason<'_> {
    IoReason {
        error,
        every_kind: true,
    }
}

/// A failure the Wizzy compiler's loader also answers, named only by the kinds `std.fs`'s `Error` tells apart, so both compilers word it alike.
pub fn fs_reason(error: &std::io::Error) -> IoReason<'_> {
    IoReason {
        error,
        every_kind: false,
    }
}

#[derive(Debug)]
pub struct IoReason<'error> {
    error: &'error std::io::Error,
    every_kind: bool,
}

impl fmt::Display for IoReason<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use std::io::ErrorKind;
        if let Some(raised) = self
            .error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Raised>())
        {
            return formatter.write_str(&raised.0);
        }
        let kind = self.error.kind();
        formatter.write_str(match kind {
            ErrorKind::NotFound => "not found",
            ErrorKind::PermissionDenied => "permission denied",
            ErrorKind::Unsupported => "unsupported operation",
            _ if !self.every_kind => "I/O error",
            ErrorKind::StorageFull => "storage full",
            ErrorKind::ReadOnlyFilesystem => "read-only file system",
            ErrorKind::IsADirectory => "is a directory",
            ErrorKind::NotADirectory => "not a directory",
            ErrorKind::DirectoryNotEmpty => "directory not empty",
            ErrorKind::AlreadyExists => "already exists",
            ErrorKind::TimedOut => "timed out",
            _ => "I/O error",
        })
    }
}
