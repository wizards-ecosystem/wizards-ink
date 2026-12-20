use super::{FsFailure, FsOutcome, FsRequest, Handle};

#[derive(Debug, Default)]
pub struct HostFiles {}

impl HostFiles {
    pub fn open_files(&self) -> usize {
        0
    }

    pub fn release_directory(&mut self, _handle: Handle) {}

    pub fn release_directories(&mut self) {}

    pub fn handle(&mut self, request: &FsRequest) -> FsOutcome {
        Err(FsFailure::Unsupported(match request {
            FsRequest::OpenDir { .. } => "fs.open_dir",
            FsRequest::ReadFile { .. } => "fs.read_file",
            FsRequest::WriteFile { .. } => "fs.write_file",
            FsRequest::ListDir { .. } => "fs.list_dir",
            FsRequest::Open { .. } => "fs.open",
            FsRequest::CreatePrivate { .. } => "fs.create_private",
            FsRequest::Read { .. } => "fs.read",
            FsRequest::Write { .. } => "fs.write",
            FsRequest::Sync { .. } => "fs.sync",
            FsRequest::FileStat { .. } => "fs.fstat",
            FsRequest::Stat { follow: true, .. } => "fs.stat",
            FsRequest::Stat { .. } => "fs.lstat",
            FsRequest::Canonical { follow: true, .. } => "fs.canonical",
            FsRequest::Canonical { .. } => "fs.canonical_entry",
            FsRequest::Mkdir { .. } => "fs.mkdir",
            FsRequest::Remove { .. } => "fs.remove",
            FsRequest::Replace { .. } => "fs.replace",
            FsRequest::Rename { .. } => "fs.rename",
            FsRequest::Lock { .. } => "fs.lock",
            FsRequest::Close { .. } => "fs.close",
        }))
    }
}
