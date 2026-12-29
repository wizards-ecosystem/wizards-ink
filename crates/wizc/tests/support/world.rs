use std::io;
use std::rc::Rc;

use wizcore::files::{Failure, Files, Kind, Metadata, OpenMode, Removal, Request};
use wizcore::foreign::Components;
use wizcore::host::{self, Host};
use wizcore::value::{Raw, Value, Width};
use wizexec::foreign::native::dispatch::{DigestArg, digest_args};
use wizexec::runtime::files::{
    FsFailure, FsReply, FsRequest, Kind as HostKind, Metadata as HostMetadata,
    OpenMode as HostOpenMode, Removal as HostRemoval,
};
use wizexec::runtime::host::{
    self as runtime_host, HostOp, HostSignal, OpId, ProcRequest, Reply, Stream,
};
use wizexec::runtime::network::AddressDenied;
use wizexec::runtime::{NativeAnswer, NetRequest, RuntimeDriver, SimulationDriver};
use wizir::foreign::evidence::EvidenceClass;
use wizir::numeric::{FixedInt, FloatKind, IntKind, RawFloat};

#[path = "world/components.rs"]
mod components;
#[path = "world/values.rs"]
mod values;

/// The oracle's host: a simulated world built from the same inputs the VM's run was given, answering the
/// requests of `[P-DRIVER]` that the oracle issues. Its host occurrences are the requests in order.
pub(crate) struct World {
    pub(crate) host: SimulationDriver,
    instances: Rc<components::Instances>,
}

impl World {
    pub(crate) fn new(
        driver: SimulationDriver,
        modules: &[wizc::project::ModuleData],
        launch: &wizexec::authority::Launch,
    ) -> Self {
        Self {
            host: driver,
            instances: Rc::new(components::Instances::new(modules, launch)),
        }
    }
}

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

fn host_op(operation: host::HostOp) -> HostOp {
    match operation {
        host::HostOp::Sleep { ms } => HostOp::Sleep { ms },
        host::HostOp::StdinLine => HostOp::Stdin {
            count: 0,
            until: None,
            line: true,
        },
        host::HostOp::StdinRead { count, until } => HostOp::Stdin {
            count,
            until,
            line: false,
        },
        host::HostOp::Read { pipe, max } => HostOp::Read { pipe, max },
        host::HostOp::Write { pipe, bytes } => HostOp::Write { pipe, bytes },
        host::HostOp::Wait { child } => HostOp::Wait { child },
        host::HostOp::Connect {
            host,
            port,
            private,
        } => HostOp::Connect {
            host,
            port,
            private,
        },
        host::HostOp::Listen { host, port } => HostOp::Listen { host, port },
        host::HostOp::Accept { listener } => HostOp::Accept { listener },
        host::HostOp::Recv { socket, max } => HostOp::Recv { socket, max },
        host::HostOp::Send { socket, bytes } => HostOp::Send { socket, bytes },
    }
}

fn core_completion(result: io::Result<Reply>) -> io::Result<host::Reply> {
    if let Err(error) = &result
        && let Some(denial) = AddressDenied::of(error)
    {
        return Ok(host::Reply::AddressDenied {
            host: denial.host.clone(),
            address: denial.address,
            reason: denial.reason,
        });
    }
    result.map(core_reply)
}

fn core_reply(reply: Reply) -> host::Reply {
    match reply {
        Reply::Done => host::Reply::Done,
        Reply::Bytes(bytes) => host::Reply::Bytes(bytes),
        Reply::Count(count) => host::Reply::Count(count),
        Reply::Exit(status) => host::Reply::Exit(match status {
            runtime_host::ExitStatus::Exited(code) => host::ExitStatus::Exited(code),
            runtime_host::ExitStatus::Signaled(signal) => host::ExitStatus::Signaled(signal),
        }),
        Reply::Socket { handle, peer } => host::Reply::Socket { handle, peer },
        Reply::Listening { handle, port } => host::Reply::Listening { handle, port },
        Reply::Stdin { octets, runs } => host::Reply::Stdin { octets, runs },
    }
}

fn host_stdio(stdio: host::Stdio) -> runtime_host::Stdio {
    match stdio {
        host::Stdio::Inherit => runtime_host::Stdio::Inherit,
        host::Stdio::Piped => runtime_host::Stdio::Piped,
        host::Stdio::Null => runtime_host::Stdio::Null,
    }
}

fn host_identity(id: host::Identity) -> runtime_host::Identity {
    runtime_host::Identity {
        pid: id.pid,
        start: id.start,
        token: id.token,
    }
}

fn core_identity(id: runtime_host::Identity) -> host::Identity {
    host::Identity {
        pid: id.pid,
        start: id.start,
        token: id.token,
    }
}

fn host_process(request: host::ProcRequest) -> ProcRequest {
    match request {
        host::ProcRequest::Spawn(spec) => ProcRequest::Spawn(runtime_host::SpawnSpec {
            exe: spec.exe,
            argv: spec.argv,
            cwd: spec.cwd,
            env: spec.env,
            stdin: host_stdio(spec.stdin),
            stdout: host_stdio(spec.stdout),
            stderr: host_stdio(spec.stderr),
        }),
        host::ProcRequest::Close { handle } => ProcRequest::Close { handle },
        host::ProcRequest::Identity { child } => ProcRequest::Identity { child },
        host::ProcRequest::Liveness { id } => ProcRequest::Liveness {
            id: host_identity(id),
        },
        host::ProcRequest::Terminate { id } => ProcRequest::Terminate {
            id: host_identity(id),
        },
    }
}

fn core_process(reply: runtime_host::ProcReply) -> host::ProcReply {
    match reply {
        runtime_host::ProcReply::Spawned(spawned) => host::ProcReply::Spawned(host::Spawned {
            child: spawned.child,
            stdin: spawned.stdin,
            stdout: spawned.stdout,
            stderr: spawned.stderr,
        }),
        runtime_host::ProcReply::Identity(id) => host::ProcReply::Identity(core_identity(id)),
        runtime_host::ProcReply::Liveness(liveness) => host::ProcReply::Liveness(match liveness {
            runtime_host::Liveness::Live => host::Liveness::Live,
            runtime_host::Liveness::Gone => host::Liveness::Gone,
            runtime_host::Liveness::Mismatched => host::Liveness::Mismatched,
            runtime_host::Liveness::Unavailable => host::Liveness::Unavailable,
        }),
        runtime_host::ProcReply::Done => host::ProcReply::Done,
    }
}

fn native_digest(arguments: &[Value]) -> String {
    digest_args(arguments.iter().map(|argument| match argument {
        Value::Str(value) => DigestArg::Text(value),
        Value::Bytes(bytes) => DigestArg::Bytes(bytes),
        Value::Datum(_) | Value::Fn(_) | Value::Closure(_) => DigestArg::Callable,
        Value::Fixed(width, bits) => {
            let kind = match width {
                Width::I8 => IntKind::I8,
                Width::I16 => IntKind::I16,
                Width::I32 => IntKind::I32,
                Width::I128 => IntKind::I128,
                Width::U8 => IntKind::U8,
                Width::U16 => IntKind::U16,
                Width::U32 => IntKind::U32,
                Width::U64 => IntKind::U64,
                Width::U128 => IntKind::U128,
            };
            DigestArg::Fixed(FixedInt::wrap(kind, *bits as u128))
        }
        Value::Raw(raw) => {
            let (kind, bits) = match raw {
                Raw::F32(bits) => (FloatKind::F32, u64::from(*bits)),
                Raw::F64(bits) => (FloatKind::F64, *bits),
            };
            DigestArg::Raw(RawFloat::from_bits(kind, bits))
        }
        other => DigestArg::Other(other),
    }))
}

impl Host for World {
    fn submit(&mut self, operation: host::HostOp) -> u64 {
        self.host.submit(host_op(operation)).0
    }

    fn complete(&mut self, block: bool) -> Vec<(u64, io::Result<host::Reply>)> {
        self.host
            .complete(block)
            .into_iter()
            .map(|completion| (completion.op.0, core_completion(completion.result)))
            .collect()
    }

    fn abandon(&mut self, operation: u64) {
        self.host.abandon(OpId(operation));
    }

    fn can_complete(&self) -> bool {
        self.host.can_complete()
    }

    fn restore_stdin(&mut self, runs: &[(u64, usize)], octets: Vec<u8>) {
        self.host.restore_stdin(runs, octets);
    }

    fn process(&mut self, request: host::ProcRequest) -> io::Result<host::ProcReply> {
        self.host.process(host_process(request)).map(core_process)
    }

    fn network(&mut self, request: host::NetRequest) -> io::Result<()> {
        self.host.network(match request {
            host::NetRequest::Shutdown { socket } => NetRequest::Shutdown { socket },
            host::NetRequest::Close { handle } => NetRequest::Close { handle },
        })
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
            Request::Canonical { dir, path, follow } => FsRequest::Canonical {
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
        self.host
            .fs(request)
            .map(|reply| match reply {
                FsReply::Handle(handle) => wizcore::files::Reply::Handle(handle),
                FsReply::Bytes(bytes) => wizcore::files::Reply::Bytes(bytes),
                FsReply::Names(names) => wizcore::files::Reply::Names(names),
                FsReply::Count(count) => wizcore::files::Reply::Count(count),
                FsReply::Flag(flag) => wizcore::files::Reply::Flag(flag),
                FsReply::Metadata(found) => wizcore::files::Reply::Metadata(core_metadata(found)),
                FsReply::Path(path) => wizcore::files::Reply::Path(path),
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
        self.host.release_directory(handle);
    }
}

impl wizcore::Driver for World {
    fn components(&self) -> Rc<dyn Components> {
        Rc::<components::Instances>::clone(&self.instances)
    }

    fn native(
        &mut self,
        call: &str,
        trust: wizcore::foreign::Trust,
        arguments: &[Value],
    ) -> io::Result<wizcore::foreign::Answer> {
        let class = match trust {
            wizcore::foreign::Trust::Trusted => EvidenceClass::TrustedNative,
            wizcore::foreign::Trust::Opaque => EvidenceClass::OpaqueNative,
        };
        self.host
            .native(call, class, &|| native_digest(arguments))
            .map(|answer| match answer {
                NativeAnswer::Twin => wizcore::foreign::Answer::Twin,
                NativeAnswer::Library => wizcore::foreign::Answer::Library,
            })
    }

    fn stdout(&mut self, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.host.stdout(octets).map_err(|error| failed(&error))
    }

    fn stderr(&mut self, text: &str) -> Result<(), wizcore::HostError> {
        self.host.stderr(text).map_err(|error| failed(&error))
    }

    fn flush(&mut self) -> Result<(), wizcore::HostError> {
        self.host.flush().map_err(|error| failed(&error))
    }

    fn args(&mut self) -> Vec<String> {
        self.host.args().to_vec()
    }

    fn executable(&mut self) -> Option<String> {
        self.host.executable()
    }

    fn fs_read(&mut self, path: &str) -> Result<String, wizcore::HostError> {
        self.host
            .fs_read_text(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write(&mut self, path: &str, text: &str) -> Result<(), wizcore::HostError> {
        self.host
            .fs_write_text(&path.into(), text)
            .map_err(|error| failed(&error))
    }

    fn fs_read_bytes(&mut self, path: &str) -> Result<Vec<u8>, wizcore::HostError> {
        self.host
            .fs_read_bytes(&path.into())
            .map_err(|error| failed(&error))
    }

    fn fs_write_bytes(&mut self, path: &str, octets: &[u8]) -> Result<(), wizcore::HostError> {
        self.host
            .fs_write_bytes(&path.into(), octets)
            .map_err(|error| failed(&error))
    }

    fn fs_exists(&mut self, path: &str) -> bool {
        self.host.fs_exists(&path.into())
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        self.host.env_var(name)
    }

    fn env_names(&mut self, admits: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.host.env_names(admits)
    }

    fn monotonic(&mut self) -> i64 {
        self.host.monotonic_ms()
    }

    fn revoke(&mut self, id: i64) {
        self.host.revoked(id);
    }

    fn signal(&mut self) -> Option<wizcore::HostSignal> {
        self.host.signal().map(|signal| match signal {
            HostSignal::Interrupt => wizcore::HostSignal::Interrupt,
            HostSignal::Terminate => wizcore::HostSignal::Terminate,
        })
    }

    fn now(&mut self) -> i64 {
        self.host.now_ms()
    }

    fn entropy(&mut self) -> u64 {
        self.host.entropy()
    }

    fn secret_bytes(&mut self, count: usize) -> Result<Vec<u8>, wizcore::HostError> {
        self.host
            .secret_bytes(count)
            .map_err(|error| failed(&error))
    }

    fn exit(&mut self, code: u8) {
        self.host.request_exit(code);
    }

    fn fs_list(&mut self, path: &str) -> Result<Vec<String>, wizcore::HostError> {
        self.host
            .fs_list_dir(&path.into())
            .map_err(|error| failed(&error))
    }

    fn is_terminal(&mut self, stream: wizcore::Stream) -> bool {
        self.host.is_terminal(match stream {
            wizcore::Stream::Input => Stream::Input,
            wizcore::Stream::Output => Stream::Output,
            wizcore::Stream::Error => Stream::Error,
        })
    }
}
