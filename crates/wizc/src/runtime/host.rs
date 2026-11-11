use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use super::files::Handle;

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

pub(super) const READ_CHUNK: u64 = 1 << 20;
/// The token of an identity whose host cannot tell when a process started.
pub(super) const UNAVAILABLE: &str = "unavailable";
pub const TERMINATE_GRACE: Duration = Duration::from_millis(500);
/// A blocked wait wakes this often to see a signal that arrived meanwhile.
const SIGNAL_TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, serde::Serialize)]
#[serde(transparent)]
pub struct OpId(pub u64);

/// What a user or supervisor sent the process: `Interrupt` is `SIGINT` or `CTRL_C`, `Terminate` is `SIGTERM` or `CTRL_BREAK`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum HostOp {
    Sleep { ms: u64 },
    Read { pipe: Handle, max: u64 },
    Write { pipe: Handle, bytes: Vec<u8> },
    Wait { child: Handle },
}

impl HostOp {
    pub fn operation(&self) -> String {
        match self {
            Self::Sleep { ms } => format!("time.sleep_ms:{ms}"),
            Self::Read { pipe, max } => format!("process.read:#{pipe}:{max}"),
            Self::Write { pipe, bytes } => format!("process.write:#{pipe}:{} bytes", bytes.len()),
            Self::Wait { child } => format!("process.wait:#{child}"),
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
    Bytes(Vec<u8>),
    Count(u64),
    Exit(ExitStatus),
}

#[derive(Debug)]
pub struct Completion {
    pub op: OpId,
    pub result: io::Result<Reply>,
}

impl Completion {
    pub fn render(&self) -> String {
        let outcome = match &self.result {
            Ok(Reply::Done) => "Ok".to_string(),
            Ok(Reply::Bytes(bytes)) => format!("Ok({} bytes)", bytes.len()),
            Ok(Reply::Count(count)) => format!("Ok({count})"),
            Ok(Reply::Exit(ExitStatus::Exited(code))) => format!("Ok(Exited({code}))"),
            Ok(Reply::Exit(ExitStatus::Signaled(signal))) => format!("Ok(Signaled({signal}))"),
            Err(error) => format!("Err({:?})", error.kind()),
        };
        format!("host.complete:#{}=>{outcome}", self.op.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stdio {
    Inherit,
    Piped,
    Null,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct SpawnSpec {
    pub exe: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Identity {
    pub pid: i64,
    pub start: i64,
    pub token: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
pub enum Liveness {
    Live,
    Gone,
    Mismatched,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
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
}

impl std::fmt::Debug for HostIo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HostIo").finish_non_exhaustive()
    }
}

impl HostIo {
    pub fn submit(&mut self, op: &HostOp) -> OpId {
        self.next_op += 1;
        let id = OpId(self.next_op);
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

    pub fn abandon(&mut self, op: OpId) {
        self.timers.retain(|(_, timer)| *timer != op);
        self.ready.retain(|completion| completion.op != op);
        self.os.abandon(op);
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
                Duration::ZERO
            } else if let Some((at, _)) = self.timers.first() {
                at.saturating_duration_since(now).min(SIGNAL_TICK)
            } else if self.os.pending() == 0 {
                return done;
            } else {
                SIGNAL_TICK
            };
            done.extend(self.os.poll(Some(wait)));
            if !done.is_empty() || !block {
                return done;
            }
        }
    }

    pub fn process(&mut self, request: &ProcRequest) -> ProcOutcome {
        match request {
            ProcRequest::Spawn(spec) => self.os.spawn(spec).map(ProcReply::Spawned),
            ProcRequest::Close { handle } => {
                self.os.close(*handle);
                Ok(ProcReply::Done)
            }
            ProcRequest::Identity { child } => self.os.identity(*child).map(ProcReply::Identity),
            ProcRequest::Liveness { id } => Ok(ProcReply::Liveness(self.os.liveness(id))),
            ProcRequest::Terminate { id } => {
                if self.os.liveness(id) == Liveness::Live {
                    self.os.terminate(id)?;
                }
                Ok(ProcReply::Done)
            }
        }
    }

    pub fn outstanding(&self) -> usize {
        self.timers.len() + self.ready.len() + self.os.pending()
    }

    pub fn open_handles(&self) -> usize {
        self.os.open_handles()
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

/// The absolute file `exe` names: a path resolves against the working directory, a bare name against `PATH`.
pub(super) fn resolve_executable(exe: &str) -> io::Result<std::path::PathBuf> {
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
    if exe.contains(['/', std::path::MAIN_SEPARATOR]) {
        return candidate(std::path::absolute(Path::new(exe))?).ok_or_else(not_found);
    }
    let path = std::env::var_os("PATH").ok_or_else(not_found)?;
    std::env::split_paths(&path)
        .find_map(|directory| candidate(directory.join(exe)))
        .map(std::path::absolute)
        .transpose()?
        .ok_or_else(not_found)
}

#[cfg(test)]
mod tests;
