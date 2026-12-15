use std::io;

use wizcore::files::{Failure, Files, Kind, Metadata, OpenMode, Removal, Request};
use wizexec::runtime::files::{
    FsFailure, FsReply, FsRequest, Kind as HostKind, Metadata as HostMetadata,
    OpenMode as HostOpenMode, Removal as HostRemoval,
};
use wizexec::runtime::host::{HostOp, HostSignal, OpId, Reply};
use wizexec::runtime::{RuntimeDriver, SimulationDriver};

/// The oracle's host: a simulated world built from the same inputs the VM's run was given, answering the
/// requests of `[P-DRIVER]` that the oracle issues. Its host occurrences are the requests in order.
pub(crate) struct World(pub(crate) SimulationDriver);

fn failed(error: &io::Error) -> wizcore::HostError {
    let kind = match error.kind() {
        io::ErrorKind::NotFound => wizcore::HostErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => wizcore::HostErrorKind::PermissionDenied,
        io::ErrorKind::Unsupported => wizcore::HostErrorKind::Unsupported,
        _ => wizcore::HostErrorKind::Other,
    };
    wizcore::HostError {
        kind,
        message: error.to_string(),
    }
}

fn host_metadata(found: Metadata) -> HostMetadata {
    HostMetadata {
        kind: match found.kind {
            Kind::File => HostKind::File,
            Kind::Dir => HostKind::Dir,
            Kind::Link => HostKind::Link,
            Kind::Other => HostKind::Other,
        },
        size: found.size,
        modified_ms: found.modified_ms,
        identity: found.identity,
        read_only: found.read_only,
    }
}

fn core_metadata(found: HostMetadata) -> Metadata {
    Metadata {
        kind: match found.kind {
            HostKind::File => Kind::File,
            HostKind::Dir => Kind::Dir,
            HostKind::Link => Kind::Link,
            HostKind::Other => Kind::Other,
        },
        size: found.size,
        modified_ms: found.modified_ms,
        identity: found.identity,
        read_only: found.read_only,
    }
}

impl Files for World {
    fn fs(&mut self, request: Request) -> Result<wizcore::files::Reply, Failure> {
        let request = match request {
            Request::OpenDir {
                parent,
                path,
                bounds,
            } => FsRequest::OpenDir {
                parent,
                path: path.into(),
                bounds,
            },
            Request::ReadFile { dir, path } => FsRequest::ReadFile {
                dir,
                path: path.into(),
            },
            Request::WriteFile { dir, path, bytes } => FsRequest::WriteFile {
                dir,
                path: path.into(),
                bytes,
            },
            Request::ListDir { dir, path } => FsRequest::ListDir {
                dir,
                path: path.into(),
            },
            Request::Open { dir, path, mode } => FsRequest::Open {
                dir,
                path: path.into(),
                mode: match mode {
                    OpenMode::Read => HostOpenMode::Read,
                    OpenMode::Entry => HostOpenMode::Entry,
                    OpenMode::Truncate => HostOpenMode::Truncate,
                    OpenMode::Append => HostOpenMode::Append,
                    OpenMode::CreateNew => HostOpenMode::CreateNew,
                },
            },
            Request::CreatePrivate { dir, path } => FsRequest::CreatePrivate {
                dir,
                path: path.into(),
            },
            Request::Read { file, max } => FsRequest::Read { file, max },
            Request::Write { file, bytes } => FsRequest::Write { file, bytes },
            Request::Sync { file } => FsRequest::Sync { file },
            Request::FileStat { file } => FsRequest::FileStat { file },
            Request::Stat { dir, path, follow } => FsRequest::Stat {
                dir,
                path: path.into(),
                follow,
            },
            Request::Mkdir { dir, path, all } => FsRequest::Mkdir {
                dir,
                path: path.into(),
                all,
            },
            Request::Remove { dir, path, what } => FsRequest::Remove {
                dir,
                path: path.into(),
                what: match what {
                    Removal::File => HostRemoval::File,
                    Removal::Dir => HostRemoval::Dir,
                    Removal::Tree => HostRemoval::Tree,
                },
            },
            Request::Replace {
                dir,
                path,
                bytes,
                expected,
            } => FsRequest::Replace {
                dir,
                path: path.into(),
                bytes,
                expected: expected.map(host_metadata),
            },
            Request::Rename { dir, from, to } => FsRequest::Rename {
                dir,
                from: from.into(),
                to: to.into(),
            },
            Request::Lock { file } => FsRequest::Lock { file },
            Request::Close { handle } => FsRequest::Close { handle },
        };
        self.0
            .fs(request)
            .map(|reply| match reply {
                FsReply::Handle(handle) => wizcore::files::Reply::Handle(handle),
                FsReply::Bytes(bytes) => wizcore::files::Reply::Bytes(bytes),
                FsReply::Names(names) => wizcore::files::Reply::Names(names),
                FsReply::Count(count) => wizcore::files::Reply::Count(count),
                FsReply::Flag(flag) => wizcore::files::Reply::Flag(flag),
                FsReply::Metadata(found) => wizcore::files::Reply::Metadata(core_metadata(found)),
                FsReply::Done => wizcore::files::Reply::Done,
            })
            .map_err(|failure| match failure {
                FsFailure::Io(error) => Failure::Io(failed(&error)),
                FsFailure::Escape(message) => Failure::Escape(message),
                FsFailure::Unsupported(what) => Failure::Unsupported(what.to_owned()),
                FsFailure::Changed(message) => Failure::Changed(message),
                FsFailure::Unsynced(message) => Failure::Unsynced(message),
            })
    }

    fn release_directory(&mut self, handle: u64) {
        self.0.release_directory(handle);
    }
}

impl wizcore::Driver for World {
    fn stdout(&mut self, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.0.stdout(octets).map_err(|error| failed(&error))
    }

    fn stderr(&mut self, text: &str) -> Result<(), wizcore::HostError> {
        self.0.stderr(text).map_err(|error| failed(&error))
    }

    fn flush(&mut self) -> Result<(), wizcore::HostError> {
        self.0.flush().map_err(|error| failed(&error))
    }

    fn args(&mut self) -> Vec<String> {
        self.0.args().to_vec()
    }

    fn executable(&mut self) -> Option<String> {
        self.0.executable()
    }

    fn fs_read(&mut self, path: &str) -> Result<String, wizcore::HostError> {
        self.0
            .fs_read_text(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write(&mut self, path: &str, text: &str) -> Result<(), wizcore::HostError> {
        self.0
            .fs_write_text(&path.into(), text)
            .map_err(|error| failed(&error))
    }

    fn fs_read_bytes(&mut self, path: &str) -> Result<Vec<u8>, wizcore::HostError> {
        self.0
            .fs_read_bytes(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write_bytes(&mut self, path: &str, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.0
            .fs_write_bytes(&path.into(), octets)
            .map_err(|error| failed(&error))
    }

    fn fs_exists(&mut self, path: &str) -> bool {
        self.0.fs_exists(&path.into())
    }

    fn stdin_line(&mut self) -> Result<Option<Vec<u8>>, wizcore::HostError> {
        self.0.read_line().map_err(|error| failed(&error))
    }

    fn stdin_read(
        &mut self,
        count: usize,
        until: Option<u8>,
    ) -> Result<Option<Vec<u8>>, wizcore::HostError> {
        self.0
            .read_bytes(count, until)
            .map_err(|error| failed(&error))
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        self.0.env_var(name)
    }

    fn env_names(&mut self, admits: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.0.env_names(admits)
    }

    fn monotonic(&mut self) -> i64 {
        self.0.monotonic_ms()
    }

    fn revoke(&mut self, id: i64) {
        self.0.revoked(id);
    }

    fn submit_sleep(&mut self, milliseconds: u64) -> u64 {
        self.0.submit(HostOp::Sleep { ms: milliseconds }).0
    }

    fn complete(&mut self, block: bool) -> Vec<(u64, Result<(), wizcore::HostError>)> {
        self.0
            .complete(block)
            .into_iter()
            .map(|completion| {
                let result = completion.result.map_err(|error| failed(&error));
                (
                    completion.op.0,
                    result.map(|reply| {
                        assert!(
                            matches!(reply, Reply::Done),
                            "Core submitted only sleep operations"
                        );
                    }),
                )
            })
            .collect()
    }

    fn abandon(&mut self, operation: u64) {
        self.0.abandon(OpId(operation));
    }

    fn signal(&mut self) -> Option<wizcore::HostSignal> {
        self.0.signal().map(|signal| match signal {
            HostSignal::Interrupt => wizcore::HostSignal::Interrupt,
            HostSignal::Terminate => wizcore::HostSignal::Terminate,
        })
    }

    fn now(&mut self) -> i64 {
        self.0.now_ms()
    }

    fn entropy(&mut self) -> u64 {
        self.0.entropy()
    }

    fn secret_bytes(&mut self, count: usize) -> Result<Vec<u8>, wizcore::HostError> {
        self.0.secret_bytes(count).map_err(|error| failed(&error))
    }

    fn exit(&mut self, code: u8) {
        self.0.request_exit(code);
    }

    fn fs_list(&mut self, path: &str) -> Result<Vec<String>, wizcore::HostError> {
        self.0
            .fs_list_dir(&path.into())
            .map_err(|error| failed(&error))
    }
}
