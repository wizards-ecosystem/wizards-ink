use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use super::RuntimeDriver;
use super::files::Handle;
use super::network::{NetOutcome, NetRequest};

#[cfg(unix)]
mod net;
#[cfg(windows)]
#[path = "host/net_windows.rs"]
mod net;
#[cfg(not(target_family = "wasm"))]
mod resolve;
pub mod signals;
#[cfg(all(unix, not(target_family = "wasm")))]
mod unix;
#[cfg(target_family = "wasm")]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(all(unix, not(target_family = "wasm")))]
use unix as os;
#[cfg(target_family = "wasm")]
use unsupported as os;
#[cfg(windows)]
use windows as os;

/// The token of an identity whose host cannot tell when a process started.
#[cfg(not(target_family = "wasm"))]
pub(super) const UNAVAILABLE: &str = "unavailable";
pub const TERMINATE_GRACE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct OpId(pub u64);

/// What a user or supervisor sent the process: `Interrupt` is `SIGINT` or `CTRL_C`, `Terminate` is `SIGTERM` or `CTRL_BREAK`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum HostSignal {
    Interrupt,
    Terminate,
}

impl HostSignal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt",
            Self::Terminate => "terminate",
        }
    }
}

/// A standard stream the host passed, in the order of `io.Stream`'s variants.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Stream {
    Input,
    Output,
    Error,
}

impl Stream {
    pub fn of_variant(variant: u32) -> Self {
        match variant {
            0 => Self::Input,
            1 => Self::Output,
            2 => Self::Error,
            _ => unreachable!("io.Stream has three variants"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "op", rename_all = "camelCase"))]
pub enum HostOp {
    Sleep {
        ms: u64,
    },
    Stdin {
        count: u64,
        until: Option<u8>,
        line: bool,
    },
    Read {
        pipe: Handle,
        max: u64,
    },
    Write {
        pipe: Handle,
        bytes: Vec<u8>,
    },
    Wait {
        child: Handle,
    },
    Connect {
        host: String,
        port: u16,
        private: bool,
    },
    Listen {
        host: String,
        port: u16,
    },
    Accept {
        listener: Handle,
    },
    Recv {
        socket: Handle,
        max: u64,
    },
    Send {
        socket: Handle,
        bytes: Vec<u8>,
    },
}

impl HostOp {
    pub fn operation(&self) -> String {
        match self {
            Self::Sleep { ms } => format!("time.sleep_ms:{ms}"),
            Self::Stdin { count, until, line } => {
                super::HostRequest::stdin(*count, *until, *line).operation()
            }
            Self::Read { pipe, max } => format!("process.read:#{pipe}:{max}"),
            Self::Write { pipe, bytes } => format!("process.write:#{pipe}:{} bytes", bytes.len()),
            Self::Wait { child } => format!("process.wait:#{child}"),
            Self::Connect { host, port, .. } => format!("net.connect:{host}:{port}"),
            Self::Listen { host, port } => format!("net.listen:{host}:{port}"),
            Self::Accept { listener } => format!("net.accept:#{listener}"),
            Self::Recv { socket, max } => format!("net.read:#{socket}:{max}"),
            Self::Send { socket, bytes } => format!("net.write:#{socket}:{} bytes", bytes.len()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitStatus {
    Exited(i64),
    Signaled(i64),
}

#[derive(Debug)]
pub enum Reply {
    Done,
    /// Standard input's octets, `None` once it has ended, with the stream position and length of each stretch of the
    /// stream they came from, in order.
    Stdin {
        octets: Option<Vec<u8>>,
        runs: Vec<(u64, usize)>,
    },
    Bytes(Vec<u8>),
    Count(u64),
    Exit(ExitStatus),
    Socket {
        handle: Handle,
        peer: String,
    },
    Listening {
        handle: Handle,
        port: u16,
    },
}

#[derive(Debug)]
pub struct Completion {
    pub op: OpId,
    pub result: io::Result<Reply>,
}

/// The stream positions of the octets at the front of standard input: each run a dropped read put back, at the
/// position it was read from, ahead of the octets no read has taken, the first of which is at `next`.
#[derive(Debug, Default)]
pub struct StdinRuns {
    runs: VecDeque<(u64, usize)>,
    next: u64,
}

impl StdinRuns {
    #[cfg(not(target_family = "wasm"))]
    pub fn is_pristine(&self) -> bool {
        self.runs.is_empty() && self.next == 0
    }

    /// A read took `count` octets from the front of standard input; their runs are appended to `taken`.
    pub fn take(&mut self, mut count: usize, taken: &mut Vec<(u64, usize)>) {
        while count > 0 {
            let (at, length) = if let Some(run) = self.runs.front_mut() {
                let length = count.min(run.1);
                let at = run.0;
                run.0 += length as u64;
                run.1 -= length;
                if run.1 == 0 {
                    self.runs.pop_front();
                }
                (at, length)
            } else {
                let at = self.next;
                self.next += count as u64;
                (at, count)
            };
            count -= length;
            match taken.last_mut() {
                Some(last) if last.0 + last.1 as u64 == at => last.1 += length,
                _ => taken.push((at, length)),
            }
        }
    }

    /// Puts back the octets a read took from `runs`, each run ahead of every octet read after it.
    pub fn restore(&mut self, input: &mut VecDeque<u8>, runs: &[(u64, usize)], octets: Vec<u8>) {
        let mut octets = octets.into_iter();
        for &(at, length) in runs {
            let index = self.runs.partition_point(|&(run, _)| run < at);
            let offset: usize = self.runs.range(..index).map(|&(_, len)| len).sum();
            let rest = input.split_off(offset);
            self.runs.insert(index, (at, length));
            input.extend(octets.by_ref().take(length));
            input.extend(rest);
        }
    }
}

impl Completion {
    /// Gives back a handle whose completion never reached a guest value.
    pub fn discard(self, driver: &mut dyn RuntimeDriver) {
        match self.result {
            Ok(Reply::Socket { handle, .. } | Reply::Listening { handle, .. }) => {
                let _ = driver.network(NetRequest::Close { handle });
            }
            Ok(Reply::Stdin {
                octets: Some(bytes),
                runs,
            }) => driver.restore_stdin(&runs, bytes),
            _ => {}
        }
    }

    pub fn render(&self) -> String {
        let outcome = match &self.result {
            Ok(Reply::Done) => "Ok".to_string(),
            Ok(Reply::Stdin {
                octets: Some(bytes),
                ..
            }) => format!("Ok({} stdin bytes)", bytes.len()),
            Ok(Reply::Stdin { octets: None, .. }) => "Ok(stdin EOF)".to_string(),
            Ok(Reply::Bytes(bytes)) => format!("Ok({} bytes)", bytes.len()),
            Ok(Reply::Count(count)) => format!("Ok({count})"),
            Ok(Reply::Exit(ExitStatus::Exited(code))) => format!("Ok(Exited({code}))"),
            Ok(Reply::Exit(ExitStatus::Signaled(signal))) => format!("Ok(Signaled({signal}))"),
            Ok(Reply::Socket { handle, peer }) => format!("Ok(socket #{handle} with {peer})"),
            Ok(Reply::Listening { handle, port }) => format!("Ok(listener #{handle} on {port})"),
            Err(error) => format!("Err({:?})", error.kind()),
        };
        format!("host.complete:#{}=>{outcome}", self.op.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Stdio {
    Inherit,
    Piped,
    Null,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SpawnSpec {
    pub exe: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Identity {
    pub pid: i64,
    pub start: i64,
    pub token: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Liveness {
    Live,
    Gone,
    Mismatched,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "op", rename_all = "camelCase"))]
pub enum ProcRequest {
    Spawn(SpawnSpec),
    Close { handle: Handle },
    Identity { child: Handle },
    Liveness { id: Identity },
    Terminate { id: Identity },
}

impl ProcRequest {
    pub fn operation(&self) -> String {
        match self {
            Self::Spawn(spec) => format!("process.spawn:{:?}", spec.exe),
            Self::Close { handle } => format!("process.close:#{handle}"),
            Self::Identity { child } => format!("process.identity:#{child}"),
            Self::Liveness { id } => format!("process.liveness:{}", id.pid),
            Self::Terminate { id } => format!("process.terminate:{}", id.pid),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Spawned {
    pub child: Handle,
    pub stdin: Option<Handle>,
    pub stdout: Option<Handle>,
    pub stderr: Option<Handle>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProcReply {
    Spawned(Spawned),
    Identity(Identity),
    Liveness(Liveness),
    Done,
}

pub type ProcOutcome = io::Result<ProcReply>;

pub fn render_proc(outcome: &ProcOutcome) -> String {
    match outcome {
        Ok(ProcReply::Spawned(spawned)) => format!(
            "Ok(child #{}, pipes {:?}/{:?}/{:?})",
            spawned.child, spawned.stdin, spawned.stdout, spawned.stderr
        ),
        Ok(ProcReply::Identity(id)) => format!("Ok({}:{}:{})", id.pid, id.start, id.token),
        Ok(ProcReply::Liveness(liveness)) => format!("Ok({liveness:?})"),
        Ok(ProcReply::Done) => "Ok".to_string(),
        Err(error) => format!("Err({:?})", error.kind()),
    }
}

/// The production engine behind `submit` and `complete`: timers here, pipes and children in the platform's `Os`.
#[derive(Default)]
pub struct HostIo {
    next_op: u64,
    timers: Vec<(Instant, OpId)>,
    ready: VecDeque<Completion>,
    os: os::Os,
    base: Option<std::path::PathBuf>,
    closed_stdin: bool,
}

impl std::fmt::Debug for HostIo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HostIo").finish_non_exhaustive()
    }
}

impl HostIo {
    pub fn close_stdin(&mut self) {
        self.closed_stdin = true;
    }

    /// A child's relative working directory names a directory below `base`.
    pub fn below(&mut self, base: std::path::PathBuf) {
        self.base = Some(base);
    }

    pub fn submit(&mut self, op: &HostOp) -> OpId {
        self.next_op += 1;
        let id = OpId(self.next_op);
        if self.closed_stdin
            && let HostOp::Stdin { count, line, .. } = op
        {
            self.ready.push_back(Completion {
                op: id,
                result: Ok(Reply::Stdin {
                    octets: (!*line && *count == 0).then(Vec::new),
                    runs: Vec::new(),
                }),
            });
            return id;
        }
        match op {
            HostOp::Sleep { ms } => self
                .timers
                .push((Instant::now() + Duration::from_millis(*ms), id)),
            _ => match self.os.start(id, op) {
                Ok(None) => {}
                Ok(Some(reply)) => self.ready.push_back(Completion {
                    op: id,
                    result: Ok(reply),
                }),
                Err(error) => self.ready.push_back(Completion {
                    op: id,
                    result: Err(error),
                }),
            },
        }
        id
    }

    /// Abandoning a completed operation closes its new handle or restores its input.
    pub fn abandon(&mut self, op: OpId) {
        self.timers.retain(|(_, timer)| *timer != op);
        for completion in std::mem::take(&mut self.ready) {
            if completion.op == op {
                match completion.result {
                    Ok(Reply::Socket { handle, .. } | Reply::Listening { handle, .. }) => {
                        let _ = self.os.network(&NetRequest::Close { handle });
                    }
                    Ok(Reply::Stdin {
                        octets: Some(bytes),
                        runs,
                    }) => self.os.restore_stdin(&runs, bytes),
                    _ => {}
                }
            } else {
                self.ready.push_back(completion);
            }
        }
        self.os.abandon(op);
    }

    pub fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        if !self.closed_stdin {
            self.os.restore_stdin(runs, bytes);
        }
    }

    pub fn complete(&mut self, block: bool) -> Vec<Completion> {
        loop {
            let mut done: Vec<Completion> = self.ready.drain(..).collect();
            let now = Instant::now();
            self.timers.sort();
            let due = self.timers.partition_point(|(at, _)| *at <= now);
            done.extend(self.timers.drain(..due).map(|(_, op)| Completion {
                op,
                result: Ok(Reply::Done),
            }));
            if block && done.is_empty() && signals::pending() {
                return done;
            }
            let wait = if !done.is_empty() || !block {
                Some(Duration::ZERO)
            } else if let Some((at, _)) = self.timers.first() {
                Some(at.saturating_duration_since(now))
            } else if self.os.pending() == 0 {
                return done;
            } else {
                None
            };
            done.extend(self.os.poll(wait));
            if !done.is_empty() || !block {
                return done;
            }
        }
    }

    pub fn spawn(&mut self, spec: &SpawnSpec) -> io::Result<Spawned> {
        if self.closed_stdin && spec.stdout == Stdio::Inherit {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "a session child must pipe or discard stdout",
            ));
        }
        let malformed = spec.env.iter().any(|(name, value)| {
            name.is_empty() || name.contains(['=', '\0']) || value.contains('\0')
        });
        if malformed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an environment entry needs a name without `=` and no NUL",
            ));
        }
        let mut placed = std::borrow::Cow::Borrowed(spec);
        if self.closed_stdin && spec.stdin == Stdio::Inherit {
            placed.to_mut().stdin = Stdio::Null;
        }
        if let Some(base) = &self.base
            && std::path::Path::new(&spec.cwd).is_relative()
        {
            placed.to_mut().cwd = base.join(&spec.cwd).to_string_lossy().into_owned();
        }
        self.os.spawn(&placed, self.base.as_deref())
    }

    pub fn process(&mut self, request: &ProcRequest) -> ProcOutcome {
        match request {
            ProcRequest::Spawn(spec) => self.spawn(spec).map(ProcReply::Spawned),
            ProcRequest::Close { handle } => {
                self.os.close(*handle);
                Ok(ProcReply::Done)
            }
            ProcRequest::Identity { child } => self.os.identity(*child).map(ProcReply::Identity),
            ProcRequest::Liveness { id } => Ok(ProcReply::Liveness(os::Os::liveness(id))),
            ProcRequest::Terminate { id } => match os::Os::liveness(id) {
                Liveness::Live => os::Os::terminate(id).map(|()| ProcReply::Done),
                Liveness::Gone | Liveness::Mismatched => Ok(ProcReply::Done),
                Liveness::Unavailable => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "this host cannot tell whether the process is the one named",
                )),
            },
        }
    }

    pub fn network(&mut self, request: &NetRequest) -> NetOutcome {
        self.os.network(request)
    }

    /// Ends every child and pipe still open, and says how many handles that was.
    pub fn finish(&mut self) -> usize {
        let open = self.os.open_handles();
        self.timers.clear();
        self.ready.clear();
        self.os.finish();
        open
    }
}

/// The absolute file `exe` names: a relative path resolves against `base` or else the working directory, a bare name against `PATH`.
#[cfg(not(target_family = "wasm"))]
pub fn resolve_executable(
    exe: &str,
    base: Option<&std::path::Path>,
) -> io::Result<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    let not_found = || io::Error::new(io::ErrorKind::NotFound, format!("{exe}: not found"));
    if exe.is_empty() || exe.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an executable needs a name without NUL",
        ));
    }
    let candidate = |path: PathBuf| -> Option<PathBuf> {
        let extended = if cfg!(windows) && path.extension().is_none() {
            path.with_extension("exe")
        } else {
            path
        };
        extended.is_file().then_some(extended)
    };
    let found = if exe.contains(['/', std::path::MAIN_SEPARATOR]) {
        let named = Path::new(exe);
        let placed = match base {
            Some(base) if named.is_relative() => base.join(named),
            _ => named.to_path_buf(),
        };
        candidate(std::path::absolute(placed)?)
    } else {
        let path = std::env::var_os("PATH").ok_or_else(not_found)?;
        std::env::split_paths(&path)
            .find_map(|directory| candidate(directory.join(exe)))
            .map(std::path::absolute)
            .transpose()?
    };
    let found = found.ok_or_else(not_found)?;
    let batch = cfg!(windows)
        && found
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|kind| {
                kind.eq_ignore_ascii_case("bat") || kind.eq_ignore_ascii_case("cmd")
            });
    if batch {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{exe}: a batch file runs through a shell, which a spawn never starts"),
        ));
    }
    Ok(found)
}
