pub mod files;
pub mod host;
pub mod network;
pub mod observations;
pub mod world;
pub use world::{SimulationWorld, WorldError};
mod scripted;
mod simulated;
mod simulated_net;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::io::{self, Write};

use crate::authority::audit::{CapabilityEvent, EventKind};
use crate::execution::{ConfigurationError, ExecutionProfile};
use wizir::foreign::evidence::EvidenceClass;

use files::{FsFailure, FsOutcome, FsRequest, HostPath};
use host::{
    Completion, HostIo, HostOp, HostSignal, OpId, ProcOutcome, ProcRequest, StdinRuns, Stream,
    render_proc, signals,
};
use network::render_net;
pub use network::{NetOutcome, NetRequest, ScriptedNetwork};
pub use scripted::ScriptedProcess;

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct EffectEvent {
    pub index: u64,
    pub operation: EffectOperation,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct EffectOperation(Cow<'static, str>);

impl EffectOperation {
    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }
}

impl From<String> for EffectOperation {
    fn from(value: String) -> Self {
        Self(Cow::Owned(value))
    }
}

impl From<&'static str> for EffectOperation {
    fn from(value: &'static str) -> Self {
        Self(Cow::Borrowed(value))
    }
}

impl fmt::Display for EffectOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Recording {
    pub seed: u64,
    pub decisions: Vec<usize>,
    pub effects: Vec<EffectEvent>,
    profile: ExecutionProfile,
    reads: Option<ReadLog>,
}

impl fmt::Debug for Recording {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Recording")
            .field("seed", &self.seed)
            .field("decisions", &self.decisions)
            .field("effects", &self.effects)
            .field("profile", &self.profile)
            .field(
                "read_count",
                &self.reads.as_ref().map(|log| log.answers.len()),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ReadLog {
    answers: Vec<RecordedRead>,
    arguments: Vec<String>,
}

impl ReadLog {
    fn capture(answers: &[RecordedRead], arguments: &[String]) -> Self {
        let observed = answers
            .iter()
            .any(|read| matches!(read.answer, ReadAnswer::Arguments));
        Self {
            answers: answers.to_vec(),
            arguments: if observed {
                arguments.to_vec()
            } else {
                Vec::new()
            },
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RecordedRead {
    index: u64,
    answer: ReadAnswer,
}

#[derive(Clone, PartialEq, Eq)]
enum ReadAnswer {
    Arguments,
    Text(HostPath, Result<String, RecordedIoError>),
    Bytes(HostPath, Result<Vec<u8>, RecordedIoError>),
    WrittenText(HostPath, String, Result<(), RecordedIoError>),
    WrittenBytes(HostPath, Vec<u8>, Result<(), RecordedIoError>),
    Directory(HostPath, Result<Vec<String>, RecordedIoError>),
    Exists(HostPath, bool),
    Terminal(Stream, bool),
    Wall(i64),
    Monotonic(i64),
    Draw(u64),
}

impl fmt::Debug for ReadLog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadLog")
            .field("read_count", &self.answers.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RecordedIoError {
    kind: io::ErrorKind,
    raw_os_error: Option<i32>,
    message: String,
}

impl RecordedIoError {
    fn capture(error: &io::Error) -> Self {
        Self {
            kind: error.kind(),
            raw_os_error: error.raw_os_error(),
            message: error.to_string(),
        }
    }

    fn restore(self) -> io::Error {
        self.raw_os_error.map_or_else(
            || io::Error::new(self.kind, self.message),
            io::Error::from_raw_os_error,
        )
    }
}

fn capture_read<T: Clone>(answer: &io::Result<T>) -> Result<T, RecordedIoError> {
    answer.as_ref().cloned().map_err(RecordedIoError::capture)
}

fn restore_read<T>(answer: Result<T, RecordedIoError>) -> io::Result<T> {
    answer.map_err(RecordedIoError::restore)
}

fn read_divergence<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "host read replay diverged",
    ))
}

fn write_divergence<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "host write replay diverged",
    ))
}

impl Recording {
    pub fn profile(&self) -> ExecutionProfile {
        self.profile
    }

    pub fn from_matrix_parts(
        seed: u64,
        profile: ExecutionProfile,
        decisions: Vec<usize>,
        effects: Vec<EffectEvent>,
    ) -> Self {
        Self {
            seed,
            decisions,
            effects,
            profile,
            reads: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct HostOccurrence {
    pub index: u64,
    pub operation: String,
    pub request: HostRequest,
    pub occurrence: u64,
    pub injected: bool,
    pub error: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "camelCase"))]
pub enum HostRequest {
    Stdout {
        text: String,
    },
    /// Standard output that is not UTF-8.
    StdoutBytes {
        bytes: Vec<u8>,
    },
    StdoutFlush,
    Stderr {
        text: String,
    },
    ReadLine,
    ReadStdin {
        count: u64,
        until: Option<u8>,
    },
    ReadText {
        path: String,
    },
    WriteText {
        path: String,
        text: String,
    },
    ReadBytes {
        path: String,
    },
    WriteBytes {
        path: String,
        bytes: Vec<u8>,
    },
    ListDirectory {
        path: String,
    },
    Fs(FsRequest),
    Native {
        call: String,
        digest: String,
    },
    Op(HostOp),
    Process(ProcRequest),
}

impl HostRequest {
    fn stdin(count: u64, until: Option<u8>, line: bool) -> Self {
        if line {
            Self::ReadLine
        } else {
            Self::ReadStdin { count, until }
        }
    }

    fn operation(&self) -> String {
        match self {
            Self::Stdout { text } => format!("stdout:{text:?}"),
            Self::StdoutBytes { bytes } => format!("stdout:{}", hex(bytes)),
            Self::StdoutFlush => "stdout.flush".to_string(),
            Self::Stderr { text } => format!("stderr:{text:?}"),
            Self::ReadLine => "stdin.read_line".to_string(),
            Self::ReadStdin { count, until: None } => format!("stdin.read_bytes:{count}"),
            Self::ReadStdin {
                count,
                until: Some(byte),
            } => format!("stdin.read_until:{byte:#04x}:{count}"),
            Self::ReadText { path } => format!("fs.read:{path:?}"),
            Self::WriteText { path, text } => format!("fs.write:{path:?}:{} bytes", text.len()),
            Self::ReadBytes { path } => format!("fs.read_bytes:{path:?}"),
            Self::WriteBytes { path, bytes } => {
                format!("fs.write_bytes:{path:?}:{} bytes", bytes.len())
            }
            Self::ListDirectory { path } => format!("fs.list_dir:{path:?}"),
            Self::Fs(request) => request.operation(),
            Self::Native { call, digest } => format!("native:{call}:{digest}"),
            Self::Op(op) => op.operation(),
            Self::Process(request) => request.operation(),
        }
    }
}

const DELAYED_EXIT_MS: u64 = 60_000;
/// The most one read answers, whatever the caller asked for.
const READ_CHUNK: u64 = 1 << 20;
const MAX_DELAY_MS: u64 = 86_400_000;

fn gone(handle: files::Handle) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no open handle #{handle}"))
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Error,
    Short(u64),
    Delay(u64),
}

#[derive(Debug)]
enum Fault {
    None,
    Error(io::Error),
    Short(u64),
    Delay(u64),
}

#[derive(Clone, Debug)]
pub struct ScriptedFault {
    pub operation: String,
    pub occurrence: u64,
    pub kind: io::ErrorKind,
    pub message: String,
    shape: Shape,
    fired: bool,
    exact: Option<(u64, HostRequest)>,
}

impl ScriptedFault {
    pub fn new(
        operation: impl Into<String>,
        occurrence: u64,
        kind: io::ErrorKind,
        message: impl Into<String>,
    ) -> Self {
        assert!(occurrence > 0, "a fault occurrence is one-based");
        Self {
            operation: operation.into(),
            occurrence,
            kind,
            message: message.into(),
            shape: Shape::Error,
            fired: false,
            exact: None,
        }
    }

    /// The fault the matrix injects at `target`: a short read, a late exit, or an error.
    pub fn for_occurrence(target: &HostOccurrence) -> Result<Self, String> {
        let shape = match &target.request {
            HostRequest::ReadStdin { .. }
            | HostRequest::Op(HostOp::Read { .. } | HostOp::Recv { .. }) => Shape::Short(1),
            HostRequest::Op(HostOp::Wait { .. }) => Shape::Delay(DELAYED_EXIT_MS),
            _ => Shape::Error,
        };
        Ok(Self {
            shape,
            ..Self::at_host_occurrence(
                target,
                io::ErrorKind::PermissionDenied,
                "deterministic single host fault",
            )?
        })
    }

    pub fn at_host_occurrence(
        target: &HostOccurrence,
        kind: io::ErrorKind,
        message: impl Into<String>,
    ) -> Result<Self, String> {
        if target.occurrence == 0 || target.operation != target.request.operation() {
            return Err("exact fault target does not match its typed host occurrence".to_string());
        }
        Ok(Self {
            exact: Some((target.index, target.request.clone())),
            ..Self::new(&target.operation, target.occurrence, kind, message)
        })
    }

    fn targets(&self, actual: &HostOccurrence) -> bool {
        match &self.exact {
            Some((index, request)) => {
                actual.index == *index
                    && actual.request == *request
                    && actual.operation == self.operation
                    && actual.occurrence == self.occurrence
            }
            None => {
                actual.operation == self.operation
                    || actual
                        .operation
                        .strip_prefix(&self.operation)
                        .is_some_and(|rest| rest.starts_with(':'))
            }
        }
    }
}

/// Who answers a binding call: the library, or the twin the binding declares.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NativeAnswer {
    Library,
    Twin,
}

#[derive(Clone, Debug)]
pub enum ScheduleStrategy {
    Fifo,
    Seeded,
    /// PCT (Burckhardt et al., ASPLOS 2010) from its own seed: `depth - 1` priority change points among decisions
    /// 1 through `steps`, then FIFO. Other randomness uses the driver's seed.
    Pct {
        seed: u64,
        depth: u32,
        steps: u64,
    },
    Replay(Vec<usize>),
}

pub trait RuntimeDriver {
    /// Whether `observe` collects, so the runtime records what only an observer reads.
    fn observing(&self) -> bool {
        false
    }
    fn observe(&mut self, _event: observations::Observation) {}
    fn observation_site(&mut self, _site: Option<observations::SourceSite>) {}
    fn observation_task(&mut self, _task: Option<observations::Task>) {}

    fn begin_execution(&mut self, _profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        Ok(())
    }

    /// Writes the bytes to standard output exactly.
    fn stdout(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn stderr(&mut self, text: &str) -> io::Result<()>;
    /// Delivers what standard output holds to the host.
    fn flush(&mut self) -> io::Result<()>;
    /// Whether the standard stream the host passed is a terminal.
    fn is_terminal(&mut self, stream: Stream) -> bool;
    fn args(&mut self) -> &[String];
    /// The path of the executable this process runs; a simulated host has none.
    fn executable(&mut self) -> Option<String>;
    fn env_var(&mut self, name: &str) -> Option<String>;
    /// The names `allowed` admits, leaving out any that is not valid Unicode; the trace holds only those.
    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String>;
    fn fs(&mut self, request: FsRequest) -> FsOutcome;
    fn revoked(&mut self, revoker: i64);
    /// Whether a program's native libraries are opened; a driver that answers every binding call from a twin never opens one.
    fn loads_native(&self) -> bool {
        true
    }
    /// Whether a host signal reaches the program, so a pending one may end a running component call; a simulated run's signals are scripted instead.
    fn takes_host_signals(&self) -> bool {
        false
    }
    /// A binding call is about to run: the driver records it with the binding's evidence `class` and says who answers; an error is the call failing before it starts. `digest` names the arguments and is asked only by a driver that records it.
    fn native(
        &mut self,
        call: &str,
        class: EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> io::Result<NativeAnswer>;
    /// A capability was narrowed, delegated, received, revoked or refused: an event for an auditor, not an effect, so no trace event.
    fn capability(&mut self, event: CapabilityEvent);
    /// The next host request is made through this capability value; for an auditor.
    fn through(&mut self, capability: &'static str);
    /// The last reference to a directory handle dropped; no request, no trace event.
    fn release_directory(&mut self, handle: u64);
    fn fs_read_text(&mut self, path: &HostPath) -> io::Result<String>;
    fn fs_write_text(&mut self, path: &HostPath, text: &str) -> io::Result<()>;
    fn fs_read_bytes(&mut self, path: &HostPath) -> io::Result<Vec<u8>>;
    fn fs_write_bytes(&mut self, path: &HostPath, bytes: &[u8]) -> io::Result<()>;
    fn fs_exists(&mut self, path: &HostPath) -> bool;
    fn fs_list_dir(&mut self, path: &HostPath) -> io::Result<Vec<String>>;
    fn now_ms(&mut self) -> i64;
    /// Milliseconds since the run began; it never goes back, and the wall clock's adjustments do not move it.
    fn monotonic_ms(&mut self) -> i64;
    /// The host signal a user or supervisor sent since the last call; a driver with none answers `None`.
    fn signal(&mut self) -> Option<HostSignal>;
    /// Starts a parking host operation; its completion arrives from `complete`.
    fn submit(&mut self, op: HostOp) -> OpId;
    /// The operations that finished; with `block`, waits for at least one when any is outstanding.
    fn complete(&mut self, block: bool) -> Vec<Completion>;
    /// The operation's task is gone: its completion, if it arrives, is dropped.
    fn abandon(&mut self, op: OpId);
    /// Whether an outstanding operation may still complete. Only simulation knows that none can; a real host's
    /// peer may always act.
    fn can_complete(&self) -> bool;
    /// Return input a completion read from the stream positions of `runs` and no task took.
    fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>);
    fn process(&mut self, request: ProcRequest) -> ProcOutcome;
    fn network(&mut self, request: NetRequest) -> NetOutcome;
    fn entropy(&mut self) -> u64;
    /// `count` bytes of secret-grade randomness; the trace names the count and never the bytes.
    fn secret_bytes(&mut self, count: usize) -> io::Result<Vec<u8>>;
    fn request_exit(&mut self, code: u8);
    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize;
    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        if let (front, []) = runnable.as_slices() {
            self.choose_task(front, event)
        } else {
            let runnable: Vec<_> = runnable.iter().copied().collect();
            self.choose_task(&runnable, event)
        }
    }
    fn effect_trace(&self) -> &[EffectEvent];
    fn requested_exits(&self) -> &[u8];
    /// The run is over: standard output is flushed, which fails as any write does.
    fn finish(&mut self) -> io::Result<()>;
}

/// A stream a production driver writes, and whether it reaches a terminal: a buffer, transcript or pipe it was
/// handed never does, and only the process's own stream, attached, asks the host.
pub struct Sink<'stream> {
    writer: &'stream mut dyn Write,
    terminal: bool,
}

impl fmt::Debug for Sink<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sink")
            .field("terminal", &self.terminal)
            .finish_non_exhaustive()
    }
}

impl<'stream> Sink<'stream> {
    pub fn captured(writer: &'stream mut dyn Write) -> Self {
        Self {
            writer,
            terminal: false,
        }
    }

    /// `writer` writes to the process's own `stream`.
    pub fn attached(writer: &'stream mut dyn Write, stream: &impl std::io::IsTerminal) -> Self {
        Self {
            writer,
            terminal: stream.is_terminal(),
        }
    }
}

pub struct ProductionDriver<'stdout> {
    args: Vec<String>,
    stdout: Sink<'stdout>,
    stderr: Sink<'stdout>,
    rng: u64,
    seed: u64,
    profile: ExecutionProfile,
    decisions: Vec<usize>,
    reads: Option<Vec<RecordedRead>>,
    files: files::HostFiles,
    host: HostIo,
    leaked_handles: usize,
    started: std::time::Instant,
    trace: Option<Vec<EffectEvent>>,
    exits: Vec<u8>,
    closed_stdin: bool,
}

/// Records an effect only when the driver was built `traced`, so an untraced run formats nothing.
macro_rules! trace {
    ($driver:ident, $operation:expr) => {
        if let Some(trace) = &mut $driver.trace {
            let index = trace.len() as u64;
            trace.push(EffectEvent {
                index,
                operation: $operation.into(),
            });
        }
    };
}

/// A seed nobody chose, reported when a program fails ([ADR-0030]).
pub fn fresh_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9E37_79B9_7F4A_7C15, |elapsed| elapsed.as_nanos() as u64);
    nanos | 1
}

impl<'stdout> ProductionDriver<'stdout> {
    /// A driver whose standard output and error are captured where the caller holds them.
    pub fn new(
        args: Vec<String>,
        seed: u64,
        stdout: &'stdout mut dyn Write,
        stderr: &'stdout mut dyn Write,
    ) -> Self {
        Self::on(args, seed, Sink::captured(stdout), Sink::captured(stderr))
    }

    pub fn on(args: Vec<String>, seed: u64, stdout: Sink<'stdout>, stderr: Sink<'stdout>) -> Self {
        Self {
            args,
            stdout,
            stderr,
            rng: seed,
            seed,
            profile: ExecutionProfile::default(),
            decisions: Vec::new(),
            reads: None,
            files: files::HostFiles::default(),
            host: HostIo::default(),
            leaked_handles: 0,
            started: std::time::Instant::now(),
            trace: None,
            exits: Vec::new(),
            closed_stdin: false,
        }
    }

    #[must_use]
    pub fn without_stdin(mut self) -> Self {
        self.closed_stdin = true;
        self.host.close_stdin();
        self
    }

    /// Keeps the effect trace `effect_trace` answers; without it the trace is empty.
    #[must_use]
    pub fn traced(mut self) -> Self {
        self.trace.get_or_insert_with(Vec::new);
        self
    }

    /// Keeps private host answers and direct file write payloads in memory for replay.
    #[must_use]
    pub fn recording_reads(mut self) -> Self {
        self.trace.get_or_insert_with(Vec::new);
        self.reads.get_or_insert_with(Vec::new);
        self
    }

    fn record_read(&mut self, answer: impl FnOnce() -> ReadAnswer) {
        if let (Some(trace), Some(reads)) = (&self.trace, &mut self.reads) {
            reads.push(RecordedRead {
                index: trace.len() as u64,
                answer: answer(),
            });
        }
    }

    pub fn recording(&self) -> Option<Recording> {
        let effects = self.trace.as_ref()?;
        let recorded = self.reads.as_ref()?;
        let mut reads = recorded.iter().peekable();
        let replayable = effects.iter().all(|event| {
            if let Some(read) = reads.next_if(|read| read.index == event.index) {
                match &read.answer {
                    ReadAnswer::Text(path, _)
                    | ReadAnswer::Bytes(path, _)
                    | ReadAnswer::WrittenText(path, ..)
                    | ReadAnswer::WrittenBytes(path, ..)
                    | ReadAnswer::Directory(path, _)
                    | ReadAnswer::Exists(path, _) => path.to_str().is_ok(),
                    ReadAnswer::Arguments
                    | ReadAnswer::Terminal(..)
                    | ReadAnswer::Wall(_)
                    | ReadAnswer::Monotonic(_)
                    | ReadAnswer::Draw(_) => true,
                }
            } else {
                replayable_effect(event.operation.as_str())
            }
        });
        if !replayable || reads.next().is_some() {
            return None;
        }
        Some(Recording {
            seed: self.seed,
            decisions: self.decisions.clone(),
            effects: effects.clone(),
            profile: self.profile,
            reads: Some(ReadLog::capture(recorded, &self.args)),
        })
    }

    /// Scoped file grants and a child's relative working directory name directories below `base` instead of below the working directory.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn below(mut self, base: std::path::PathBuf) -> Self {
        self.host.below(base.clone());
        self.files = files::HostFiles::below(base);
        self
    }

    pub fn open_files(&self) -> usize {
        self.files.open_files()
    }

    /// The process handles still open when the run ended; the driver closed them, and a program should have.
    pub fn leaked_process_handles(&self) -> usize {
        self.leaked_handles
    }
}

impl fmt::Debug for ProductionDriver<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProductionDriver")
            .finish_non_exhaustive()
    }
}

impl RuntimeDriver for ProductionDriver<'_> {
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.profile = profile;
        Ok(())
    }

    fn stdout(&mut self, bytes: &[u8]) -> io::Result<()> {
        let result = self.stdout.writer.write_all(bytes);
        trace!(
            self,
            format!(
                "{}=>{}",
                stdout_request(bytes).operation(),
                io_result(&result)
            )
        );
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = self.stdout.writer.flush();
        trace!(self, format!("stdout.flush=>{}", io_result(&result)));
        result
    }

    fn stderr(&mut self, text: &str) -> io::Result<()> {
        let result = self.stderr.writer.write_all(text.as_bytes());
        trace!(self, format!("stderr:{text:?}=>{}", io_result(&result)));
        result
    }

    fn is_terminal(&mut self, stream: Stream) -> bool {
        let terminal = match stream {
            Stream::Input => {
                !self.closed_stdin && std::io::IsTerminal::is_terminal(&std::io::stdin())
            }
            Stream::Output => self.stdout.terminal,
            Stream::Error => self.stderr.terminal,
        };
        self.record_read(|| ReadAnswer::Terminal(stream, terminal));
        trace!(
            self,
            format!("io.is_terminal:{}=>{terminal}", stream.name())
        );
        terminal
    }

    fn args(&mut self) -> &[String] {
        self.record_read(|| ReadAnswer::Arguments);
        trace!(self, format!("env.args=>{} args", self.args.len()));
        &self.args
    }

    fn executable(&mut self) -> Option<String> {
        let path = std::env::current_exe()
            .ok()
            .and_then(|path| path.into_os_string().into_string().ok());
        trace!(
            self,
            format!("env.executable=>{}", redacted_option(path.as_ref()))
        );
        path
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        let value = std::env::var(name).ok();
        trace!(
            self,
            format!("env:{name:?}=>{}", redacted_option(value.as_ref()))
        );
        value
    }

    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut names: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| allowed(name))
            .collect();
        names.sort();
        trace!(self, format!("env.names=>{} names", names.len()));
        names
    }

    fn revoked(&mut self, revoker: i64) {
        trace!(self, format!("cap.revoke:#{revoker}"));
    }

    fn native(
        &mut self,
        call: &str,
        _class: EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> io::Result<NativeAnswer> {
        trace!(self, format!("native:{call}:{}", digest()));
        Ok(NativeAnswer::Library)
    }

    fn capability(&mut self, _event: CapabilityEvent) {}

    fn through(&mut self, _capability: &'static str) {}

    fn release_directory(&mut self, handle: u64) {
        self.files.release_directory(handle);
    }

    fn fs(&mut self, request: FsRequest) -> FsOutcome {
        let outcome = self.files.handle(&request);
        trace!(
            self,
            format!("{}=>{}", request.operation(), files::render(&outcome))
        );
        outcome
    }

    fn fs_read_text(&mut self, path: &HostPath) -> io::Result<String> {
        let result = path.to_path().and_then(std::fs::read_to_string);
        self.record_read(|| ReadAnswer::Text(path.clone(), capture_read(&result)));
        trace!(
            self,
            format!(
                "fs.read:{path:?}=>{}",
                read_result(&result, String::len, "bytes")
            )
        );
        result
    }

    fn fs_write_text(&mut self, path: &HostPath, text: &str) -> io::Result<()> {
        let result = path.to_path().and_then(|path| std::fs::write(path, text));
        self.record_read(|| {
            ReadAnswer::WrittenText(path.clone(), text.to_string(), capture_read(&result))
        });
        trace!(
            self,
            format!(
                "fs.write:{path:?}:{} bytes=>{}",
                text.len(),
                io_result(&result)
            )
        );
        result
    }

    fn fs_read_bytes(&mut self, path: &HostPath) -> io::Result<Vec<u8>> {
        let result = path.to_path().and_then(std::fs::read);
        self.record_read(|| ReadAnswer::Bytes(path.clone(), capture_read(&result)));
        trace!(
            self,
            format!(
                "fs.read_bytes:{path:?}=>{}",
                read_result(&result, Vec::len, "bytes")
            )
        );
        result
    }

    fn fs_write_bytes(&mut self, path: &HostPath, bytes: &[u8]) -> io::Result<()> {
        let result = path.to_path().and_then(|path| std::fs::write(path, bytes));
        self.record_read(|| {
            ReadAnswer::WrittenBytes(path.clone(), bytes.to_vec(), capture_read(&result))
        });
        trace!(
            self,
            format!(
                "fs.write_bytes:{path:?}:{} bytes=>{}",
                bytes.len(),
                io_result(&result)
            )
        );
        result
    }

    fn fs_exists(&mut self, path: &HostPath) -> bool {
        let exists = path.to_path().is_ok_and(std::path::Path::exists);
        self.record_read(|| ReadAnswer::Exists(path.clone(), exists));
        trace!(self, format!("fs.exists:{path:?}=>{exists}"));
        exists
    }

    fn fs_list_dir(&mut self, path: &HostPath) -> io::Result<Vec<String>> {
        let result = (|| {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(path.to_path()?)? {
                names.push(directory_entry_name(entry?.file_name())?);
            }
            names.sort();
            Ok(names)
        })();
        self.record_read(|| ReadAnswer::Directory(path.clone(), capture_read(&result)));
        trace!(
            self,
            format!(
                "fs.list_dir:{path:?}=>{}",
                read_result(&result, Vec::len, "entries")
            )
        );
        result
    }

    fn now_ms(&mut self) -> i64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as i64);
        self.record_read(|| ReadAnswer::Wall(now));
        trace!(self, format!("time.now_ms=>{now}"));
        now
    }

    fn monotonic_ms(&mut self) -> i64 {
        let elapsed = i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX);
        self.record_read(|| ReadAnswer::Monotonic(elapsed));
        trace!(self, format!("time.monotonic_ms=>{elapsed}"));
        elapsed
    }

    fn takes_host_signals(&self) -> bool {
        true
    }

    fn signal(&mut self) -> Option<HostSignal> {
        let signal = signals::take()?;
        trace!(self, format!("host.signal:{}", signal.name()));
        Some(signal)
    }

    fn submit(&mut self, op: HostOp) -> OpId {
        let id = self.host.submit(&op);
        trace!(self, format!("host.submit:#{}:{}", id.0, op.operation()));
        id
    }

    fn complete(&mut self, block: bool) -> Vec<Completion> {
        let done = self.host.complete(block);
        for completion in &done {
            trace!(self, completion.render());
        }
        done
    }

    fn abandon(&mut self, op: OpId) {
        self.host.abandon(op);
        trace!(self, format!("host.abandon:#{}", op.0));
    }

    fn can_complete(&self) -> bool {
        true
    }

    fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        self.host.restore_stdin(runs, bytes);
    }

    fn process(&mut self, request: ProcRequest) -> ProcOutcome {
        let outcome = self.host.process(&request);
        trace!(
            self,
            format!("{}=>{}", request.operation(), render_proc(&outcome))
        );
        outcome
    }

    fn network(&mut self, request: NetRequest) -> NetOutcome {
        let outcome = self.host.network(&request);
        trace!(
            self,
            format!("{}=>{}", request.operation(), render_net(&outcome))
        );
        outcome
    }

    fn entropy(&mut self) -> u64 {
        let value = next_random(&mut self.rng);
        self.record_read(|| ReadAnswer::Draw(value));
        trace!(self, format!("random.draw=>{value}"));
        value
    }

    fn secret_bytes(&mut self, count: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; count];
        let result = fill_secret(&mut bytes).map(|()| bytes);
        trace!(self, secret_event(count, &result));
        result
    }

    fn request_exit(&mut self, code: u8) {
        self.exits.push(code);
        trace!(self, format!("proc.exit:{code}=>Ok"));
    }

    fn choose_task(&mut self, runnable: &[usize], _event: u64) -> usize {
        if self.reads.is_some() {
            self.decisions.push(runnable[0]);
        }
        trace!(self, "schedule");
        0
    }

    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, _event: u64) -> usize {
        if self.reads.is_some() {
            self.decisions.push(runnable[0]);
        }
        trace!(self, "schedule");
        0
    }

    fn effect_trace(&self) -> &[EffectEvent] {
        self.trace.as_deref().unwrap_or_default()
    }

    fn requested_exits(&self) -> &[u8] {
        &self.exits
    }

    fn finish(&mut self) -> io::Result<()> {
        let flushed = self.stdout.writer.flush();
        self.leaked_handles = self.host.finish();
        self.files.release_directories();
        flushed
    }
}

#[derive(Debug)]
pub struct SimulationDriver {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Keyed by `rooted` paths, as are `directories`, `links`, `others` and `roots`.
    pub files: BTreeMap<String, Vec<u8>>,
    pub directories: BTreeSet<String>,
    pub links: BTreeMap<String, String>,
    /// Entries that are neither a file nor a directory, such as a pipe or a device.
    pub others: BTreeSet<String>,
    /// Files whose permissions refuse a write.
    pub read_only: BTreeSet<String>,
    pub roots: BTreeSet<String>,
    /// The standard streams that answer as a terminal; none does unless the world says so.
    pub terminals: BTreeSet<Stream>,
    /// Standard input, one byte stream that `read_line` and `read_bytes` both consume.
    pub stdin: VecDeque<u8>,
    stdin_runs: StdinRuns,
    pub scripts: Vec<ScriptedProcess>,
    pub network: ScriptedNetwork,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub now_ms: i64,
    /// Signals the simulated host sends, each when virtual time reaches its first field.
    pub signals: Vec<(i64, HostSignal)>,
    pub strategy: ScheduleStrategy,
    monotonic_ms: i64,
    seed: u64,
    profile: ExecutionProfile,
    handles: simulated::Handles,
    scripted: scripted::State,
    simulated_net: simulated_net::State,
    admission_refused: bool,
    entropy_rng: u64,
    secrets_rng: u64,
    schedule_rng: u64,
    trace: Vec<EffectEvent>,
    exits: Vec<u8>,
    delegations: u64,
    decisions: Vec<usize>,
    replay_at: usize,
    expected_effects: Option<Vec<EffectEvent>>,
    expected_reads: Option<ReadLog>,
    replay_read_at: usize,
    divergence: Option<String>,
    faults: Vec<ScriptedFault>,
    fault_counts: BTreeMap<String, u64>,
    host_occurrences: Vec<HostOccurrence>,
    host_counts: BTreeMap<String, u64>,
    fault_files: Option<BTreeMap<String, Vec<u8>>>,
    fault_stdin: Option<Vec<u8>>,
    fault_now_ms: Option<i64>,
    task_priorities: BTreeMap<usize, u64>,
    pct_changes: BTreeSet<u64>,
    pct_planned: bool,
    last_task: Option<usize>,
    lowest_priority: u64,
}

impl SimulationDriver {
    pub fn new(seed: u64) -> Self {
        Self::with_profile(seed, ExecutionProfile::default())
    }

    #[must_use]
    pub fn with_profile(seed: u64, profile: ExecutionProfile) -> Self {
        Self {
            args: Vec::new(),
            env: BTreeMap::new(),
            files: BTreeMap::new(),
            directories: BTreeSet::new(),
            links: BTreeMap::new(),
            others: BTreeSet::new(),
            read_only: BTreeSet::new(),
            roots: BTreeSet::new(),
            terminals: BTreeSet::new(),
            stdin: VecDeque::new(),
            stdin_runs: StdinRuns::default(),
            scripts: Vec::new(),
            network: ScriptedNetwork::default(),
            stdout: Vec::new(),
            stderr: String::new(),
            now_ms: 0,
            signals: Vec::new(),
            strategy: ScheduleStrategy::Seeded,
            monotonic_ms: 0,
            seed,
            profile,
            handles: simulated::Handles::default(),
            scripted: scripted::State::default(),
            simulated_net: simulated_net::State::default(),
            admission_refused: false,
            entropy_rng: seed ^ 0xA076_1D64_78BD_642F,
            secrets_rng: seed ^ SECRETS_STREAM,
            schedule_rng: seed ^ SCHEDULE_STREAM,
            trace: Vec::new(),
            exits: Vec::new(),
            delegations: 0,
            decisions: Vec::new(),
            replay_at: 0,
            expected_effects: None,
            expected_reads: None,
            replay_read_at: 0,
            divergence: None,
            faults: Vec::new(),
            fault_counts: BTreeMap::new(),
            host_occurrences: Vec::new(),
            host_counts: BTreeMap::new(),
            fault_files: None,
            fault_stdin: None,
            fault_now_ms: None,
            task_priorities: BTreeMap::new(),
            pct_changes: BTreeSet::new(),
            pct_planned: false,
            last_task: None,
            lowest_priority: u64::MAX,
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn can_snapshot_initial_world(&self, seed: u64, profile: ExecutionProfile) -> bool {
        self.seed == seed
            && self.profile == profile
            && matches!(&self.strategy, ScheduleStrategy::Fifo)
            && self.stdin_runs.is_pristine()
            && self.stdout.is_empty()
            && self.stderr.is_empty()
            && self.monotonic_ms == 0
            && self.handles.is_pristine()
            && self.scripted.is_pristine()
            && self.simulated_net.is_pristine()
            && !self.admission_refused
            && self.entropy_rng == (self.seed ^ 0xA076_1D64_78BD_642F)
            && self.secrets_rng == (self.seed ^ SECRETS_STREAM)
            && self.schedule_rng == (self.seed ^ SCHEDULE_STREAM)
            && self.trace.is_empty()
            && self.exits.is_empty()
            && self.delegations == 0
            && self.decisions.is_empty()
            && self.replay_at == 0
            && self.expected_effects.is_none()
            && self.expected_reads.is_none()
            && self.replay_read_at == 0
            && self.divergence.is_none()
            && self.faults.is_empty()
            && self.fault_counts.is_empty()
            && self.host_occurrences.is_empty()
            && self.host_counts.is_empty()
            && self.fault_files.is_none()
            && self.fault_stdin.is_none()
            && self.fault_now_ms.is_none()
            && self.task_priorities.is_empty()
            && self.pct_changes.is_empty()
            && !self.pct_planned
            && self.last_task.is_none()
            && self.lowest_priority == u64::MAX
    }

    /// Standard output as text, with any byte that is not UTF-8 shown as U+FFFD.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn replay(recording: Recording) -> Self {
        let mut driver = Self::with_profile(recording.seed, recording.profile);
        driver.strategy = ScheduleStrategy::Replay(recording.decisions);
        driver.expected_effects = Some(recording.effects);
        driver.expected_reads = recording.reads;
        driver
    }

    pub fn take_matrix_record(&mut self) -> MatrixRecord {
        MatrixRecord {
            host_occurrences: std::mem::take(&mut self.host_occurrences),
            fault_files: self.fault_files.take(),
            fault_stdin: self.fault_stdin.take(),
            fault_now_ms: self.fault_now_ms.take(),
            decisions: std::mem::take(&mut self.decisions),
            effects: std::mem::take(&mut self.trace),
            requested_exits: std::mem::take(&mut self.exits),
        }
    }

    pub fn recording(&self) -> Recording {
        Recording {
            seed: self.seed,
            decisions: self.decisions.clone(),
            effects: self.trace.clone(),
            profile: self.profile,
            reads: self
                .expected_reads
                .as_ref()
                .map(|log| ReadLog::capture(&log.answers[..self.replay_read_at], &log.arguments)),
        }
    }

    pub fn profile(&self) -> ExecutionProfile {
        self.profile
    }

    fn recorded_arguments(&self, observed: bool) -> &[String] {
        match &self.expected_reads {
            Some(log) if observed => &log.arguments,
            _ => &[],
        }
    }

    fn replay_read<T>(
        &mut self,
        extract: impl FnOnce(&ReadAnswer) -> Option<T>,
        refused: impl FnOnce() -> T,
    ) -> Option<T> {
        let expected = &self.expected_reads.as_ref()?.answers;
        let index = self.trace.len() as u64;
        let answer = expected
            .get(self.replay_read_at)
            .filter(|answer| answer.index == index)
            .and_then(|answer| extract(&answer.answer));
        if let Some(answer) = answer {
            self.replay_read_at += 1;
            return Some(answer);
        }
        self.divergence
            .get_or_insert_with(|| format!("host replay diverged at event {index}"));
        Some(refused())
    }

    pub fn script_fault(&mut self, fault: ScriptedFault) {
        self.faults.push(fault);
    }

    pub fn host_occurrences(&self) -> &[HostOccurrence] {
        &self.host_occurrences
    }

    pub fn fault_files(&self) -> Option<&BTreeMap<String, Vec<u8>>> {
        self.fault_files.as_ref()
    }

    pub fn fault_stdin(&self) -> Option<&[u8]> {
        self.fault_stdin.as_deref()
    }

    pub fn open_files(&self) -> usize {
        self.handles.open_files()
    }

    pub fn outstanding_operations(&self) -> usize {
        self.scripted.outstanding()
    }

    pub fn delegations(&self) -> u64 {
        self.delegations
    }

    pub fn applied_faults(&self) -> usize {
        self.faults.iter().filter(|fault| fault.fired).count()
    }

    pub fn decisions(&self) -> &[usize] {
        &self.decisions
    }

    pub fn divergence(&self) -> Option<&str> {
        self.divergence.as_deref()
    }

    fn record_host_request(&mut self, operation: &str, request: HostRequest) -> Option<io::Error> {
        let due = self.due_fault(operation, request)?;
        Some(self.inject_fault(due))
    }

    fn record_host_op(&mut self, operation: &str, request: HostRequest) -> Fault {
        let Some(due) = self.due_fault(operation, request) else {
            return Fault::None;
        };
        let shape = self.faults[due].shape;
        let error = self.inject_fault(due);
        match shape {
            Shape::Error => Fault::Error(error),
            Shape::Short(limit) => Fault::Short(limit),
            Shape::Delay(ms) => Fault::Delay(ms),
        }
    }

    fn due_fault(&mut self, operation: &str, request: HostRequest) -> Option<usize> {
        let count = self.host_counts.entry(operation.to_string()).or_default();
        *count += 1;
        self.host_occurrences.push(HostOccurrence {
            index: self.host_occurrences.len() as u64,
            operation: operation.to_string(),
            request,
            occurrence: *count,
            injected: false,
            error: None,
        });
        let actual = self.host_occurrences.last().expect("a host occurrence");
        let matching: Vec<usize> = self
            .faults
            .iter()
            .enumerate()
            .filter(|(_, fault)| !fault.fired && fault.targets(actual))
            .map(|(index, _)| index)
            .collect();
        if matching.is_empty() {
            return None;
        }
        let keys: BTreeSet<String> = matching
            .iter()
            .filter(|index| self.faults[**index].exact.is_none())
            .map(|index| self.faults[*index].operation.clone())
            .collect();
        for key in keys {
            let count = self.fault_counts.entry(key).or_default();
            *count += 1;
        }
        matching.into_iter().find(|index| {
            let fault = &self.faults[*index];
            fault.exact.is_some() || self.fault_counts[&fault.operation] == fault.occurrence
        })
    }

    fn inject_fault(&mut self, index: usize) -> io::Error {
        self.faults[index].fired = true;
        self.fault_files = Some(self.files.clone());
        self.fault_stdin = Some(self.stdin.iter().copied().collect());
        self.fault_now_ms = Some(self.now_ms);
        self.host_occurrences
            .last_mut()
            .expect("a host occurrence")
            .injected = true;
        io::Error::new(self.faults[index].kind, self.faults[index].message.clone())
    }

    fn finish_host<T: fmt::Debug>(
        &mut self,
        operation: &str,
        result: io::Result<T>,
    ) -> io::Result<T> {
        self.host_result(&result);
        self.event(format!("{operation}=>{}", io_result(&result)));
        result
    }

    fn host_result<T>(&mut self, result: &io::Result<T>) {
        if let Some(occurrence) = self.host_occurrences.last_mut() {
            occurrence.error = result
                .as_ref()
                .err()
                .map(|error| format!("{:?}", error.kind()));
        }
    }

    fn event(&mut self, operation: impl Into<EffectOperation>) {
        let event = EffectEvent {
            index: self.trace.len() as u64,
            operation: operation.into(),
        };
        if let Some(expected) = &self.expected_effects {
            match expected.get(event.index as usize) {
                Some(wanted) if wanted == &event => {}
                Some(wanted) => {
                    self.divergence.get_or_insert_with(|| {
                        format!(
                            "effect replay diverged at event {}: expected {:?}, got {:?}",
                            event.index, wanted.operation, event.operation
                        )
                    });
                }
                None => {
                    self.divergence.get_or_insert_with(|| {
                        format!(
                            "effect replay ended before event {} ({:?})",
                            event.index, event.operation
                        )
                    });
                }
            }
        }
        self.trace.push(event);
    }

    fn record_choice(&mut self, task: usize) {
        self.replay_at += 1;
        self.last_task = Some(task);
        self.decisions.push(task);
        self.event("schedule");
    }

    fn pct_index(&mut self, runnable: &[usize], event: u64, depth: u32, steps: u64) -> usize {
        if event > steps {
            return 0;
        }
        if !self.pct_planned {
            self.pct_planned = true;
            for _ in 1..depth {
                let point = 1 + next_random(&mut self.schedule_rng) % steps.max(1);
                self.pct_changes.insert(point);
            }
        }
        for task in runnable {
            if !self.task_priorities.contains_key(task) {
                let priority = next_random(&mut self.schedule_rng);
                self.lowest_priority = self.lowest_priority.min(priority);
                self.task_priorities.insert(*task, priority);
            }
        }
        if self.pct_changes.contains(&event)
            && let Some(task) = self.last_task
        {
            self.lowest_priority = self.lowest_priority.saturating_sub(1);
            self.task_priorities.insert(task, self.lowest_priority);
        }
        runnable
            .iter()
            .enumerate()
            .max_by_key(|(_, task)| (self.task_priorities[task], std::cmp::Reverse(**task)))
            .map_or(0, |(index, _)| index)
    }

    fn entries(&self) -> impl Iterator<Item = &String> {
        self.files
            .keys()
            .chain(&self.directories)
            .chain(self.links.keys())
            .chain(&self.others)
    }

    fn is_directory(&self, path: &str) -> bool {
        path == "/"
            || self.directories.contains(path)
            || self.entries().any(|entry| {
                entry
                    .strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
    }

    fn has_file_ancestor(&self, path: &str) -> bool {
        let mut parent = path;
        while let Some((prefix, _)) = parent.rsplit_once('/') {
            if self.files.contains_key(prefix) {
                return true;
            }
            parent = prefix;
        }
        false
    }

    fn refuse_non_file(&self, path: &str) -> io::Result<()> {
        if self.is_directory(path) {
            return Err(io::Error::new(io::ErrorKind::IsADirectory, path));
        }
        if self.has_file_ancestor(path) {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, path));
        }
        Ok(())
    }

    fn read_file(
        &mut self,
        operation: &str,
        request: HostRequest,
        path: &str,
    ) -> io::Result<Vec<u8>> {
        if let Some(error) = self.record_host_request(operation, request) {
            return Err(error);
        }
        self.load(path)
    }

    fn write_file(
        &mut self,
        operation: &str,
        request: HostRequest,
        path: String,
        bytes: &[u8],
    ) -> io::Result<()> {
        if let Some(error) = self.record_host_request(operation, request) {
            return Err(error);
        }
        self.store(path, bytes)
    }

    fn list_directory(&self, path: &str) -> io::Result<Vec<String>> {
        if self.files.contains_key(path) || self.has_file_ancestor(path) {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, path));
        }
        if !self.is_directory(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, path));
        }
        let prefix = if path == "/" {
            "/".to_string()
        } else {
            format!("{path}/")
        };
        let mut names = BTreeSet::new();
        for candidate in self.entries() {
            if let Some(rest) = candidate.strip_prefix(&prefix)
                && let Some(name) = rest.split('/').next()
                && !name.is_empty()
            {
                names.insert(name.to_string());
            }
        }
        Ok(names.into_iter().collect())
    }

    /// The key a path names in the simulated filesystem, whose working directory is `/`.
    pub fn rooted(path: &str) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        format!("/{}", parts.join("/"))
    }

    fn normalized_path(path: &HostPath) -> io::Result<String> {
        let normalized = path.to_str()?.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        Ok(if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        })
    }
}

impl RuntimeDriver for SimulationDriver {
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.admission_refused = self.profile != profile;
        if self.profile == profile {
            self.begin_simulation();
            return Ok(());
        }
        let replay =
            self.expected_effects.is_some() || matches!(self.strategy, ScheduleStrategy::Replay(_));
        if self.profile.max_call_depth() != profile.max_call_depth() {
            return if replay {
                Err(ConfigurationError::ReplayCallDepth {
                    recorded: self.profile.max_call_depth(),
                    requested: profile.max_call_depth(),
                })
            } else {
                Err(ConfigurationError::DriverCallDepth {
                    configured: self.profile.max_call_depth(),
                    requested: profile.max_call_depth(),
                })
            };
        }
        if replay {
            Err(ConfigurationError::ReplayMemory {
                recorded: self.profile.max_memory(),
                requested: profile.max_memory(),
            })
        } else {
            Err(ConfigurationError::DriverMemory {
                configured: self.profile.max_memory(),
                requested: profile.max_memory(),
            })
        }
    }

    fn stdout(&mut self, bytes: &[u8]) -> io::Result<()> {
        let request = stdout_request(bytes);
        let operation = request.operation();
        let result = if let Some(error) = self.record_host_request(&operation, request) {
            Err(error)
        } else {
            self.stdout.extend_from_slice(bytes);
            Ok(())
        };
        self.finish_host(&operation, result)
    }

    fn flush(&mut self) -> io::Result<()> {
        let request = HostRequest::StdoutFlush;
        let operation = request.operation();
        let result = match self.record_host_request(&operation, request) {
            Some(error) => Err(error),
            None => Ok(()),
        };
        self.finish_host(&operation, result)
    }

    fn stderr(&mut self, text: &str) -> io::Result<()> {
        let request = HostRequest::Stderr {
            text: text.to_string(),
        };
        let operation = request.operation();
        let result = if let Some(error) = self.record_host_request(&operation, request) {
            Err(error)
        } else {
            self.stderr.push_str(text);
            Ok(())
        };
        self.finish_host(&operation, result)
    }

    fn is_terminal(&mut self, stream: Stream) -> bool {
        let terminal = self
            .replay_read(
                |answer| match answer {
                    ReadAnswer::Terminal(expected, value) if *expected == stream => Some(*value),
                    _ => None,
                },
                || false,
            )
            .unwrap_or_else(|| self.terminals.contains(&stream));
        self.event(format!("io.is_terminal:{}=>{terminal}", stream.name()));
        terminal
    }

    fn args(&mut self) -> &[String] {
        let Some(recorded) = self.replay_read(
            |answer| matches!(answer, ReadAnswer::Arguments).then_some(true),
            || false,
        ) else {
            self.event(format!("env.args=>{:?}", self.args));
            return &self.args;
        };
        self.event(format!(
            "env.args=>{} args",
            self.recorded_arguments(recorded).len()
        ));
        self.recorded_arguments(recorded)
    }

    fn executable(&mut self) -> Option<String> {
        self.event("env.executable=>None".to_string());
        None
    }

    fn env_var(&mut self, name: &str) -> Option<String> {
        let value = self.env.get(name).cloned();
        self.event(format!("env:{name:?}=>{value:?}"));
        value
    }

    fn env_names(&mut self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        let names: Vec<String> = self
            .env
            .keys()
            .filter(|name| allowed(name))
            .cloned()
            .collect();
        self.event(format!("env.names=>{names:?}"));
        names
    }

    fn release_directory(&mut self, handle: u64) {
        self.handles.release_directory(handle);
    }

    fn capability(&mut self, event: CapabilityEvent) {
        if event.kind == EventKind::Delegated {
            self.delegations += 1;
        }
    }

    fn revoked(&mut self, revoker: i64) {
        self.event(format!("cap.revoke:#{revoker}"));
    }

    fn through(&mut self, _capability: &'static str) {}

    fn loads_native(&self) -> bool {
        false
    }

    fn native(
        &mut self,
        call: &str,
        _class: EvidenceClass,
        digest: &dyn Fn() -> String,
    ) -> io::Result<NativeAnswer> {
        let request = HostRequest::Native {
            call: call.to_string(),
            digest: digest(),
        };
        let operation = request.operation();
        let result = match self.record_host_request(&operation, request) {
            Some(error) => Err(error),
            None => Ok(NativeAnswer::Twin),
        };
        self.finish_host(&operation, result)
    }

    fn fs(&mut self, request: FsRequest) -> FsOutcome {
        let operation = request.operation();
        let outcome = match self.record_host_request(&operation, HostRequest::Fs(request.clone())) {
            Some(error) => Err(FsFailure::Io(error)),
            None => self.sim_fs(&request),
        };
        if let Some(occurrence) = self.host_occurrences.last_mut() {
            occurrence.error = match &outcome {
                Err(FsFailure::Io(error)) => Some(format!("{:?}", error.kind())),
                _ => None,
            };
        }
        self.event(format!("{operation}=>{}", files::render(&outcome)));
        outcome
    }

    fn fs_read_text(&mut self, path: &HostPath) -> io::Result<String> {
        let recorded = self.replay_read(
            |read| match read {
                ReadAnswer::Text(expected, answer) if expected == path => {
                    Some(restore_read(answer.clone()))
                }
                _ => None,
            },
            read_divergence,
        );
        let shown = path.clone();
        let path = Self::normalized_path(path)?;
        let request = HostRequest::ReadText { path: path.clone() };
        let operation = if recorded.is_some() {
            format!("fs.read:{shown:?}")
        } else {
            request.operation()
        };
        let result = match recorded {
            Some(result) => result,
            None => self
                .read_file(&operation, request, &Self::rooted(&path))
                .and_then(|bytes| {
                    String::from_utf8(bytes).map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "stream did not contain valid UTF-8",
                        )
                    })
                }),
        };
        if self.expected_reads.is_none() {
            self.finish_host(&operation, result)
        } else {
            self.event(format!(
                "{operation}=>{}",
                read_result(&result, String::len, "bytes")
            ));
            result
        }
    }

    fn fs_write_text(&mut self, path: &HostPath, text: &str) -> io::Result<()> {
        if let Some(result) = self.replay_read(
            |read| match read {
                ReadAnswer::WrittenText(expected, written, answer)
                    if expected == path && written.as_str() == text =>
                {
                    Some(restore_read(answer.clone()))
                }
                _ => None,
            },
            write_divergence,
        ) {
            self.event(format!(
                "fs.write:{path:?}:{} bytes=>{}",
                text.len(),
                io_result(&result)
            ));
            return result;
        }
        let path = Self::normalized_path(path)?;
        let request = HostRequest::WriteText {
            path: path.clone(),
            text: text.to_string(),
        };
        let operation = request.operation();
        let result = self.write_file(&operation, request, Self::rooted(&path), text.as_bytes());
        self.finish_host(&operation, result)
    }

    fn fs_read_bytes(&mut self, path: &HostPath) -> io::Result<Vec<u8>> {
        let recorded = self.replay_read(
            |read| match read {
                ReadAnswer::Bytes(expected, answer) if expected == path => {
                    Some(restore_read(answer.clone()))
                }
                _ => None,
            },
            read_divergence,
        );
        let shown = path.clone();
        let path = Self::normalized_path(path)?;
        let request = HostRequest::ReadBytes { path: path.clone() };
        let operation = if recorded.is_some() {
            format!("fs.read_bytes:{shown:?}")
        } else {
            request.operation()
        };
        let result = match recorded {
            Some(result) => result,
            None => self.read_file(&operation, request, &Self::rooted(&path)),
        };
        if self.expected_reads.is_none() {
            self.host_result(&result);
        }
        self.event(format!(
            "{operation}=>{}",
            if self.expected_reads.is_none() {
                bytes_result(&result)
            } else {
                read_result(&result, Vec::len, "bytes")
            }
        ));
        result
    }

    fn fs_write_bytes(&mut self, path: &HostPath, bytes: &[u8]) -> io::Result<()> {
        if let Some(result) = self.replay_read(
            |read| match read {
                ReadAnswer::WrittenBytes(expected, written, answer)
                    if expected == path && written.as_slice() == bytes =>
                {
                    Some(restore_read(answer.clone()))
                }
                _ => None,
            },
            write_divergence,
        ) {
            self.event(format!(
                "fs.write_bytes:{path:?}:{} bytes=>{}",
                bytes.len(),
                io_result(&result)
            ));
            return result;
        }
        let path = Self::normalized_path(path)?;
        let request = HostRequest::WriteBytes {
            path: path.clone(),
            bytes: bytes.to_vec(),
        };
        let operation = request.operation();
        let result = self.write_file(&operation, request, Self::rooted(&path), bytes);
        self.finish_host(&operation, result)
    }

    fn fs_exists(&mut self, path: &HostPath) -> bool {
        if let Some(exists) = self.replay_read(
            |read| match read {
                ReadAnswer::Exists(expected, value) if expected == path => Some(*value),
                _ => None,
            },
            || false,
        ) {
            self.event(format!("fs.exists:{path:?}=>{exists}"));
            return exists;
        }
        let (shown, exists) = match Self::normalized_path(path) {
            Ok(path) => {
                let key = Self::rooted(&path);
                let exists = self.files.contains_key(&key) || self.is_directory(&key);
                (path, exists)
            }
            Err(_) => (path.to_string(), false),
        };
        self.event(format!("fs.exists:{shown:?}=>{exists}"));
        exists
    }

    fn fs_list_dir(&mut self, path: &HostPath) -> io::Result<Vec<String>> {
        let recorded = self.replay_read(
            |read| match read {
                ReadAnswer::Directory(expected, answer) if expected == path => {
                    Some(restore_read(answer.clone()))
                }
                _ => None,
            },
            read_divergence,
        );
        let shown = path.clone();
        let path = Self::normalized_path(path)?;
        let request = HostRequest::ListDirectory { path: path.clone() };
        let operation = if recorded.is_some() {
            format!("fs.list_dir:{shown:?}")
        } else {
            request.operation()
        };
        let result = match recorded {
            Some(result) => result,
            None => match self.record_host_request(&operation, request) {
                Some(error) => Err(error),
                None => self.list_directory(&Self::rooted(&path)),
            },
        };
        if self.expected_reads.is_none() {
            self.finish_host(&operation, result)
        } else {
            self.event(format!(
                "{operation}=>{}",
                read_result(&result, Vec::len, "entries")
            ));
            result
        }
    }

    fn now_ms(&mut self) -> i64 {
        let now = self
            .replay_read(
                |answer| match answer {
                    ReadAnswer::Wall(value) => Some(*value),
                    _ => None,
                },
                || 0,
            )
            .unwrap_or(self.now_ms);
        self.event(format!("time.now_ms=>{now}"));
        now
    }

    fn monotonic_ms(&mut self) -> i64 {
        let elapsed = self
            .replay_read(
                |answer| match answer {
                    ReadAnswer::Monotonic(value) => Some(*value),
                    _ => None,
                },
                || 0,
            )
            .unwrap_or(self.monotonic_ms);
        self.event(format!("time.monotonic_ms=>{elapsed}"));
        elapsed
    }

    fn signal(&mut self) -> Option<HostSignal> {
        let due = self
            .signals
            .iter()
            .enumerate()
            .filter(|(_, (at, _))| *at <= self.now_ms)
            .min_by_key(|(_, (at, _))| *at)
            .map(|(index, _)| index)?;
        let (_, signal) = self.signals.remove(due);
        self.event(format!("host.signal:{}", signal.name()));
        Some(signal)
    }

    fn submit(&mut self, op: HostOp) -> OpId {
        let operation = op.operation();
        let fault = if matches!(op, HostOp::Sleep { .. }) {
            Fault::None
        } else {
            let request = match &op {
                HostOp::Stdin { count, until, line } => HostRequest::stdin(*count, *until, *line),
                _ => HostRequest::Op(op.clone()),
            };
            self.record_host_op(&operation, request)
        };
        let id = self.sim_submit(op, fault);
        self.event(format!("host.submit:#{}:{operation}", id.0));
        id
    }

    fn complete(&mut self, block: bool) -> Vec<Completion> {
        let done = self.sim_complete(block);
        for completion in &done {
            self.event(completion.render());
        }
        done
    }

    fn abandon(&mut self, op: OpId) {
        self.sim_abandon(op);
        self.event(format!("host.abandon:#{}", op.0));
    }

    fn can_complete(&self) -> bool {
        self.scripted.any_due() || !self.signals.is_empty()
    }

    fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        self.stdin_runs.restore(&mut self.stdin, runs, bytes);
    }

    fn process(&mut self, request: ProcRequest) -> ProcOutcome {
        let operation = request.operation();
        let outcome = if matches!(request, ProcRequest::Spawn(_)) {
            let outcome =
                match self.record_host_request(&operation, HostRequest::Process(request.clone())) {
                    Some(error) => Err(error),
                    None => self.sim_process(&request),
                };
            self.host_result(&outcome);
            outcome
        } else {
            self.sim_process(&request)
        };
        self.event(format!("{operation}=>{}", render_proc(&outcome)));
        outcome
    }

    fn network(&mut self, request: NetRequest) -> NetOutcome {
        let operation = request.operation();
        let outcome = self.sim_network(&request);
        self.event(format!("{operation}=>{}", render_net(&outcome)));
        outcome
    }

    fn entropy(&mut self) -> u64 {
        let value = self
            .replay_read(
                |answer| match answer {
                    ReadAnswer::Draw(value) => Some(*value),
                    _ => None,
                },
                || 0,
            )
            .unwrap_or_else(|| next_random(&mut self.entropy_rng));
        self.event(format!("random.draw=>{value}"));
        value
    }

    fn secret_bytes(&mut self, count: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(count + 7);
        while bytes.len() < count {
            bytes.extend(next_random(&mut self.secrets_rng).to_le_bytes());
        }
        bytes.truncate(count);
        self.event(secret_event(count, &Ok(())));
        Ok(bytes)
    }

    fn request_exit(&mut self, code: u8) {
        self.exits.push(code);
        self.event(format!("proc.exit:{code}=>Ok"));
    }

    fn choose_task(&mut self, runnable: &[usize], event: u64) -> usize {
        let index = match &self.strategy {
            ScheduleStrategy::Fifo => 0,
            ScheduleStrategy::Seeded => self.pct_index(runnable, event, 3, 10_000),
            ScheduleStrategy::Pct { seed, depth, steps } => {
                let (seed, depth, steps) = (*seed, *depth, *steps);
                if !self.pct_planned {
                    self.schedule_rng = seed ^ SCHEDULE_STREAM;
                }
                self.pct_index(runnable, event, depth, steps)
            }
            ScheduleStrategy::Replay(expected) => {
                let Some(&task) = expected.get(self.replay_at) else {
                    self.divergence
                        .get_or_insert_with(|| format!("replay ended at decision {event}"));
                    self.replay_at += 1;
                    self.decisions.push(runnable[0]);
                    self.event("schedule");
                    return 0;
                };
                runnable
                    .iter()
                    .position(|candidate| *candidate == task)
                    .unwrap_or_else(|| {
                        self.divergence.get_or_insert_with(|| {
                            format!(
                                "replay diverged at decision {event}: task {task} is not runnable"
                            )
                        });
                        0
                    })
            }
        };
        self.record_choice(runnable[index]);
        index
    }

    fn choose_queued_task(&mut self, runnable: &VecDeque<usize>, event: u64) -> usize {
        if matches!(self.strategy, ScheduleStrategy::Fifo) {
            self.record_choice(runnable[0]);
            return 0;
        }
        if let (front, []) = runnable.as_slices() {
            self.choose_task(front, event)
        } else {
            let runnable: Vec<_> = runnable.iter().copied().collect();
            self.choose_task(&runnable, event)
        }
    }

    fn effect_trace(&self) -> &[EffectEvent] {
        &self.trace
    }

    fn requested_exits(&self) -> &[u8] {
        &self.exits
    }

    fn finish(&mut self) -> io::Result<()> {
        self.handles.release_directories();
        if self.admission_refused || self.divergence.is_some() {
            return Ok(());
        }
        if let Some(expected) = &self.expected_effects
            && self.trace.len() < expected.len()
        {
            self.divergence = Some(format!(
                "effect replay ended at event {}; {} recorded event(s) remain",
                self.trace.len(),
                expected.len() - self.trace.len()
            ));
            return Ok(());
        }
        if let Some(ReadLog {
            answers: expected, ..
        }) = &self.expected_reads
            && self.replay_read_at < expected.len()
        {
            self.divergence = Some(format!(
                "host replay ended with {} answer(s) remaining",
                expected.len() - self.replay_read_at
            ));
        }
        if let ScheduleStrategy::Replay(expected) = &self.strategy
            && self.replay_at < expected.len()
        {
            self.divergence = Some(format!(
                "schedule replay ended at decision {}; {} recorded decision(s) remain",
                self.replay_at,
                expected.len() - self.replay_at
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct MatrixRecord {
    pub host_occurrences: Vec<HostOccurrence>,
    pub fault_files: Option<BTreeMap<String, Vec<u8>>>,
    pub fault_stdin: Option<Vec<u8>>,
    pub fault_now_ms: Option<i64>,
    pub decisions: Vec<usize>,
    pub effects: Vec<EffectEvent>,
    pub requested_exits: Vec<u8>,
}

/// Bytes in a trace or request, as `Bytes` shows them.
fn hex(bytes: &[u8]) -> String {
    crate::interp::value::WzBytes::new(bytes.to_vec()).to_string()
}

fn io_result<T: fmt::Debug>(result: &io::Result<T>) -> String {
    match result {
        Ok(value) => format!("Ok({value:?})"),
        Err(error) => format!("Err({:?}, {:?})", error.kind(), error.to_string()),
    }
}

pub fn stdout_request(bytes: &[u8]) -> HostRequest {
    match std::str::from_utf8(bytes) {
        Ok(text) => HostRequest::Stdout {
            text: text.to_string(),
        },
        Err(_) => HostRequest::StdoutBytes {
            bytes: bytes.to_vec(),
        },
    }
}

fn read_result<T>(result: &io::Result<T>, size: impl FnOnce(&T) -> usize, unit: &str) -> String {
    match result {
        Ok(value) => format!("Ok({} {unit})", size(value)),
        Err(error) => format!("Err({:?})", error.kind()),
    }
}

fn bytes_result(result: &io::Result<Vec<u8>>) -> String {
    match result {
        Ok(bytes) => format!("Ok({})", hex(bytes)),
        Err(error) => format!("Err({:?}, {:?})", error.kind(), error.to_string()),
    }
}

fn redacted_option<T>(value: Option<&T>) -> &'static str {
    if value.is_some() {
        "Some(<redacted>)"
    } else {
        "None"
    }
}

fn replayable_effect(operation: &str) -> bool {
    operation == "schedule"
        || (operation.starts_with("stdout:") && operation.ends_with("=>Ok(())"))
        || operation == "stdout.flush=>Ok(())"
        || (operation.starts_with("stderr:") && operation.ends_with("=>Ok(())"))
        || operation.starts_with("proc.exit:")
        || operation.starts_with("cap.revoke:")
}

#[expect(
    clippy::unnecessary_debug_formatting,
    reason = "the name is not Unicode, so its escapes show it"
)]
fn directory_entry_name(name: std::ffi::OsString) -> io::Result<String> {
    name.into_string().map_err(|name| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("name is not valid Unicode: {name:?}"),
        )
    })
}

/// The simulated secrets stream's offset from the seed, independent of the replayable and scheduling streams.
const SECRETS_STREAM: u64 = 0x8CB9_2BA7_2F3D_8DD7;
const SCHEDULE_STREAM: u64 = 0xE703_7ED1_A0B4_28DB;

fn secret_event<T>(count: usize, result: &io::Result<T>) -> String {
    match result {
        Ok(_) => format!("secrets.bytes:{count}=><redacted>"),
        Err(error) => format!("secrets.bytes:{count}=>Err({:?})", error.kind()),
    }
}

#[cfg(not(target_family = "wasm"))]
fn fill_secret(bytes: &mut [u8]) -> io::Result<()> {
    getrandom::fill(bytes).map_err(|error| io::Error::other(error.to_string()))
}

#[cfg(target_family = "wasm")]
fn fill_secret(_bytes: &mut [u8]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this host has no secure random source",
    ))
}

fn next_random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut mixed = *state;
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mixed ^ (mixed >> 31)
}

#[cfg(test)]
mod recording_tests {
    use super::{HostPath, ProductionDriver, RuntimeDriver, SimulationDriver};

    #[test]
    fn seeded_and_pct_return_to_fifo_after_their_horizons_and_replay() {
        for strategy in [
            super::ScheduleStrategy::Seeded,
            super::ScheduleStrategy::Pct {
                seed: 7,
                depth: 3,
                steps: 4,
            },
        ] {
            let horizon = match strategy {
                super::ScheduleStrategy::Pct { steps, .. } => steps,
                _ => 10_000,
            };
            let mut driver = SimulationDriver::new(7);
            driver.strategy = strategy;
            let mut twin = SimulationDriver::new(7);
            twin.strategy = driver.strategy.clone();
            for event in 0..horizon + 5 {
                let mut runnable = [3, 7, 11];
                runnable.rotate_left(event as usize % 3);
                let choice = driver.choose_task(&runnable, event);
                assert_eq!(choice, twin.choose_task(&runnable, event));
                if event > horizon {
                    assert_eq!(choice, 0, "event {event}, horizon {horizon}");
                }
            }
            let mut replay = SimulationDriver::replay(driver.recording());
            for event in 0..horizon + 5 {
                let mut runnable = [3, 7, 11];
                runnable.rotate_left(event as usize % 3);
                replay.choose_task(&runnable, event);
            }
            assert_eq!(driver.decisions, replay.decisions);
            assert!(replay.divergence.is_none());
        }
    }

    #[test]
    fn production_writes_replay_without_touching_the_host() {
        let root = std::env::temp_dir().join(format!(
            "wizexec-write-replay-{}-{}",
            std::process::id(),
            super::fresh_seed()
        ));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("answer.txt");
        let missing = root.join("missing").join("answer.txt");
        let path = HostPath::from(file.to_str().unwrap());
        let missing_path = HostPath::from(missing.to_str().unwrap());
        let text = "private text payload";
        let bytes = b"private byte payload";
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut production =
            ProductionDriver::new(Vec::new(), 17, &mut stdout, &mut stderr).recording_reads();
        let exercise = |driver: &mut dyn RuntimeDriver| {
            driver.fs_write_text(&path, text).unwrap();
            assert_eq!(driver.fs_read_text(&path).unwrap(), text);
            driver.fs_write_bytes(&path, bytes).unwrap();
            assert_eq!(driver.fs_read_bytes(&path).unwrap(), bytes);
            for result in [
                driver.fs_write_text(&missing_path, text),
                driver.fs_write_bytes(&missing_path, bytes),
            ] {
                assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
            }
        };
        exercise(&mut production);
        let recording = production.recording().unwrap();
        let shown = format!("{recording:?}");
        assert!(!shown.contains(text));
        assert!(!shown.contains(std::str::from_utf8(bytes).unwrap()));
        assert!(!shown.contains(&format!("{bytes:?}")));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&root).unwrap();

        let mut replay = SimulationDriver::replay(recording.clone());
        exercise(&mut replay);
        replay.finish().unwrap();
        assert_eq!(replay.divergence(), None);
        assert_eq!(replay.recording(), recording);
        assert!(!root.exists());

        let mut wrong = SimulationDriver::replay(recording.clone());
        assert!(wrong.fs_write_text(&path, "Private text payload").is_err());
        assert!(wrong.divergence().is_some());

        let mut wrong = SimulationDriver::replay(recording.clone());
        assert!(
            wrong
                .fs_write_text(&HostPath::from("other.txt"), text)
                .is_err()
        );
        assert!(wrong.divergence().is_some());

        let mut wrong = SimulationDriver::replay(recording.clone());
        assert!(wrong.fs_write_bytes(&path, text.as_bytes()).is_err());
        assert!(wrong.divergence().is_some());

        let mut wrong = SimulationDriver::replay(recording);
        wrong.fs_write_text(&path, text).unwrap();
        assert_eq!(wrong.fs_read_text(&path).unwrap(), text);
        assert!(
            wrong
                .fs_write_bytes(&path, b"Private byte payload")
                .is_err()
        );
        assert!(wrong.divergence().is_some());
        assert!(!root.exists());
    }

    #[test]
    fn production_reads_replay_after_the_host_files_disappear() {
        let root = std::env::temp_dir().join(format!(
            "wizexec-read-replay-{}-{}",
            std::process::id(),
            super::fresh_seed()
        ));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("answer.txt");
        let content = "private fixture answer";
        std::fs::write(&file, content).unwrap();
        let file_path = HostPath::from(file.to_str().unwrap());
        let root_path = HostPath::from(root.to_str().unwrap());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let arguments = vec!["private command argument".to_string()];
        let mut production = ProductionDriver::new(arguments.clone(), 17, &mut stdout, &mut stderr)
            .recording_reads();
        let names = vec!["answer.txt".to_string()];
        assert_eq!(production.fs_read_text(&file_path).unwrap(), content);
        assert_eq!(
            production.fs_read_bytes(&file_path).unwrap().as_slice(),
            content.as_bytes()
        );
        assert_eq!(production.fs_list_dir(&root_path).unwrap(), names);
        assert!(production.fs_exists(&file_path));
        assert_eq!(production.args(), arguments);
        let draw = production.entropy();
        assert_eq!(production.args(), arguments);
        let wall = production.now_ms();
        let monotonic = production.monotonic_ms();
        let terminal = production.is_terminal(super::Stream::Output);
        let recording = production.recording().unwrap();
        assert!(!format!("{recording:?}").contains(content));
        assert!(!format!("{recording:?}").contains(&arguments[0]));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&root).unwrap();

        let mut replay = SimulationDriver::replay(recording.clone());
        assert_eq!(replay.fs_read_text(&file_path).unwrap(), content);
        let prefix = replay.recording();
        assert!(prefix.reads.as_ref().unwrap().arguments.is_empty());
        let mut prefix = SimulationDriver::replay(prefix);
        assert_eq!(prefix.fs_read_text(&file_path).unwrap(), content);
        prefix.finish().unwrap();
        assert_eq!(prefix.divergence(), None);
        assert_eq!(
            replay.fs_read_bytes(&file_path).unwrap().as_slice(),
            content.as_bytes()
        );
        assert_eq!(replay.fs_list_dir(&root_path).unwrap(), names);
        assert!(replay.fs_exists(&file_path));
        assert_eq!(replay.args(), arguments);
        assert_eq!(replay.entropy(), draw);
        assert_eq!(replay.args(), arguments);
        assert_eq!(replay.now_ms(), wall);
        assert_eq!(replay.monotonic_ms(), monotonic);
        assert_eq!(replay.is_terminal(super::Stream::Output), terminal);
        replay.finish().unwrap();
        assert_eq!(replay.divergence(), None);
        assert_eq!(replay.recording(), recording);

        let mut wrong = SimulationDriver::replay(recording);
        assert!(wrong.fs_read_text(&HostPath::from("other.txt")).is_err());
        assert!(wrong.divergence().is_some());

        let mut clock =
            ProductionDriver::new(Vec::new(), 17, &mut stdout, &mut stderr).recording_reads();
        clock.now_ms();
        let mut wrong = SimulationDriver::replay(clock.recording().unwrap());
        assert_eq!(wrong.monotonic_ms(), 0);
        assert!(wrong.divergence().is_some());

        let mut wrong = SimulationDriver::replay(clock.recording().unwrap());
        assert_eq!(wrong.entropy(), 0);
        assert!(wrong.divergence().is_some());
        let mut wrong = SimulationDriver::replay(clock.recording().unwrap());
        wrong.args = arguments;
        assert!(wrong.args().is_empty());
        assert!(wrong.divergence().is_some());
        clock.executable();
        assert!(clock.recording().is_none());
    }
}
