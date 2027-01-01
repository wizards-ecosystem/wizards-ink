use std::collections::{BTreeMap, VecDeque};
use std::io;

use super::files::Handle;
use super::host::{
    Completion, ExitStatus, HostOp, Identity, Liveness, OpId, ProcOutcome, ProcReply, ProcRequest,
    Reply, SpawnSpec, Spawned, Stdio,
};
use super::{Fault, MAX_DELAY_MS, SimulationDriver};

const TOKEN: &str = "sim";
const FIRST_PID: i64 = 1000;

/// One child the world scripts: what it writes, how it ends, and how long each of its completions takes.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct ScriptedProcess {
    pub exe: String,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
    pub code: i64,
    pub signal: Option<i64>,
    pub pid: i64,
    pub delay_ms: u64,
}

impl ScriptedProcess {
    pub fn validate(&self) -> Result<(), String> {
        if self.exe.is_empty() || self.exe.contains('\0') {
            return Err("a scripted process needs an executable name without NUL".to_string());
        }
        if self.stdout.iter().chain(&self.stderr).any(String::is_empty) {
            return Err(format!(
                "scripted process `{}` has an empty output chunk, which would read as end of file",
                self.exe
            ));
        }
        if self
            .signal
            .is_some_and(|signal| !(1..=64).contains(&signal))
        {
            return Err(format!(
                "scripted process `{}` needs a signal between 1 and 64",
                self.exe
            ));
        }
        if i32::try_from(self.code).is_err() {
            return Err(format!(
                "scripted process `{}` needs an exit code that fits 32 bits",
                self.exe
            ));
        }
        if !(0..=i64::from(i32::MAX)).contains(&self.pid) {
            return Err(format!(
                "scripted process `{}` needs a process id of 0 (assigned) or a positive 32-bit number",
                self.exe
            ));
        }
        if self.delay_ms > MAX_DELAY_MS {
            return Err(format!(
                "scripted process `{}` needs a delay of at most {MAX_DELAY_MS} ms",
                self.exe
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
enum Pipe {
    Output { child: Handle, stream: Stream },
    Input { child: Handle },
}

#[derive(Debug)]
struct Child {
    pid: i64,
    start: i64,
    stdout: VecDeque<Vec<u8>>,
    stderr: VecDeque<Vec<u8>>,
    status: ExitStatus,
    delay_ms: u64,
    pipes: Vec<Handle>,
}

const NEVER: i64 = i64::MAX;

#[derive(Debug)]
pub(super) struct Outstanding {
    due: i64,
    pub(super) op: HostOp,
    fault: Fault,
    claim: Option<usize>,
}

#[derive(Debug, Default)]
pub(super) struct State {
    next_op: u64,
    next_handle: Handle,
    spawned: i64,
    used: Vec<bool>,
    children: BTreeMap<Handle, Child>,
    pipes: BTreeMap<Handle, Pipe>,
    pub(super) outstanding: BTreeMap<OpId, Outstanding>,
}

impl State {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn is_pristine(&self) -> bool {
        self.next_op == 0
            && self.next_handle == Handle::default()
            && self.spawned == 0
            && self.used.is_empty()
            && self.children.is_empty()
            && self.pipes.is_empty()
            && self.outstanding.is_empty()
    }

    pub(super) fn outstanding(&self) -> usize {
        self.outstanding.len()
    }

    /// Whether an outstanding operation will become due.
    pub(super) fn any_due(&self) -> bool {
        self.outstanding
            .values()
            .any(|outstanding| outstanding.due != NEVER)
    }
}

fn due_after(now_ms: i64, delay: u64) -> i64 {
    now_ms.saturating_add(i64::try_from(delay).unwrap_or(i64::MAX))
}

fn held(fault: &Fault) -> u64 {
    match fault {
        Fault::Delay(ms) => *ms,
        _ => 0,
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

impl SimulationDriver {
    pub(super) fn sim_submit(&mut self, op: HostOp, fault: Fault) -> OpId {
        self.scripted.next_op += 1;
        let id = OpId(self.scripted.next_op);
        let (net_delay, claim) = self.net_timing(&op);
        let never = self.net_waits(&op, claim, &fault);
        let delay = match &op {
            HostOp::Sleep { ms } => *ms,
            HostOp::Stdin { .. } => 0,
            HostOp::Read { pipe, .. } | HostOp::Write { pipe, .. } => self
                .pipe_child(*pipe)
                .map_or(0, |child| self.scripted.children[&child].delay_ms),
            HostOp::Wait { child } => self
                .scripted
                .children
                .get(child)
                .map_or(0, |child| child.delay_ms),
            HostOp::Connect { .. }
            | HostOp::Listen { .. }
            | HostOp::Accept { .. }
            | HostOp::Recv { .. }
            | HostOp::Send { .. } => net_delay,
        };
        let due = if never {
            NEVER
        } else {
            due_after(self.now_ms, delay.saturating_add(held(&fault)))
        };
        self.scripted.outstanding.insert(
            id,
            Outstanding {
                due,
                op,
                fault,
                claim,
            },
        );
        id
    }

    /// Makes due now each operation parked on the program's own peer that no longer waits, and each accept waiting
    /// for a scripted client whose listener a connection of the program's own reached first.
    pub(super) fn wake_parked(&mut self) {
        let woken: Vec<OpId> = self
            .scripted
            .outstanding
            .iter()
            .filter(|(_, parked)| {
                if parked.due == NEVER {
                    !self.net_waits(&parked.op, parked.claim, &parked.fault)
                } else {
                    parked.claim.is_some() && self.backlogged(&parked.op)
                }
            })
            .map(|(id, _)| *id)
            .collect();
        for id in woken {
            if let Some(parked) = self.scripted.outstanding.get_mut(&id) {
                parked.due = parked.due.min(due_after(self.now_ms, held(&parked.fault)));
            }
        }
    }

    pub(super) fn sim_abandon(&mut self, op: OpId) {
        if let Some(abandoned) = self.scripted.outstanding.remove(&op) {
            self.release_client(abandoned.claim);
        }
    }

    pub(super) fn sim_complete(&mut self, block: bool) -> Vec<Completion> {
        let Some(earliest) = self
            .scripted
            .outstanding
            .values()
            .map(|o| o.due)
            .filter(|due| *due != NEVER)
            .chain(self.signals.iter().map(|(at, _)| *at))
            .min()
        else {
            return Vec::new();
        };
        if block {
            let reached = self.now_ms.max(earliest);
            self.monotonic_ms += reached - self.now_ms;
            self.now_ms = reached;
        }
        let mut due: Vec<(i64, OpId)> = self
            .scripted
            .outstanding
            .iter()
            .filter(|(_, outstanding)| outstanding.due != NEVER && outstanding.due <= self.now_ms)
            .map(|(id, outstanding)| (outstanding.due, *id))
            .collect();
        due.sort_unstable();
        due.into_iter()
            .filter_map(|(_, id)| {
                let outstanding = self.scripted.outstanding.remove(&id)?;
                Some(Completion {
                    op: id,
                    result: self.finish_op(outstanding),
                })
            })
            .collect()
    }

    fn pipe_child(&self, pipe: Handle) -> Option<Handle> {
        match self.scripted.pipes.get(&pipe)? {
            Pipe::Output { child, .. } | Pipe::Input { child } => Some(*child),
        }
    }

    fn finish_op(&mut self, outstanding: Outstanding) -> io::Result<Reply> {
        let Outstanding {
            op, fault, claim, ..
        } = outstanding;
        if let Fault::Error(error) = fault {
            self.release_client(claim);
            return Err(error);
        }
        if matches!(
            op,
            HostOp::Connect { .. }
                | HostOp::Listen { .. }
                | HostOp::Accept { .. }
                | HostOp::Recv { .. }
                | HostOp::Send { .. }
        ) {
            return self.net_finish(op, claim, &fault);
        }
        let limit = match fault {
            Fault::Short(limit) => limit.max(1),
            _ => u64::MAX,
        };
        match op {
            HostOp::Sleep { .. } => Ok(Reply::Done),
            HostOp::Stdin { count, until, line } => {
                let limit = if line {
                    usize::MAX
                } else {
                    usize::try_from(count.min(limit)).unwrap_or(usize::MAX)
                };
                if limit == 0 {
                    return Ok(Reply::Stdin {
                        octets: Some(Vec::new()),
                        runs: Vec::new(),
                    });
                }
                let window = limit.min(self.stdin.len());
                let marker = if line { Some(b'\n') } else { until };
                let taken = marker
                    .and_then(|byte| self.stdin.iter().take(window).position(|&b| b == byte))
                    .map_or(window, |at| at + 1);
                let mut runs = Vec::new();
                self.stdin_runs.take(taken, &mut runs);
                Ok(Reply::Stdin {
                    octets: (taken > 0).then(|| self.stdin.drain(..taken).collect()),
                    runs,
                })
            }
            HostOp::Read { pipe, max } => {
                let Some(Pipe::Output { child, stream }) = self.scripted.pipes.get(&pipe) else {
                    return Err(invalid("not a readable pipe"));
                };
                let (child, stream) = (*child, *stream);
                let state = self
                    .scripted
                    .children
                    .get_mut(&child)
                    .ok_or_else(|| invalid("the pipe's child is closed"))?;
                let queue = match stream {
                    Stream::Stdout => &mut state.stdout,
                    Stream::Stderr => &mut state.stderr,
                };
                let Some(mut chunk) = queue.pop_front() else {
                    return Ok(Reply::Bytes(Vec::new()));
                };
                let take = usize::try_from(max.min(limit)).unwrap_or(usize::MAX);
                if chunk.len() > take {
                    queue.push_front(chunk.split_off(take));
                }
                Ok(Reply::Bytes(chunk))
            }
            HostOp::Write { pipe, bytes } => match self.scripted.pipes.get(&pipe) {
                Some(Pipe::Input { .. }) => {
                    let accepted = bytes
                        .len()
                        .min(usize::try_from(limit).unwrap_or(usize::MAX));
                    Ok(Reply::Count(accepted as u64))
                }
                _ => Err(invalid("not a writable pipe")),
            },
            HostOp::Wait { child } => self
                .scripted
                .children
                .get(&child)
                .map(|child| Reply::Exit(child.status))
                .ok_or_else(|| invalid("the child is closed")),
            HostOp::Connect { .. }
            | HostOp::Listen { .. }
            | HostOp::Accept { .. }
            | HostOp::Recv { .. }
            | HostOp::Send { .. } => unreachable!("network operations finish above"),
        }
    }

    pub(super) fn sim_process(&mut self, request: &ProcRequest) -> ProcOutcome {
        match request {
            ProcRequest::Spawn(spec) => self.sim_spawn(spec),
            ProcRequest::Close { handle } => {
                if let Some(child) = self.scripted.children.remove(handle) {
                    for pipe in child.pipes {
                        self.scripted.pipes.remove(&pipe);
                    }
                }
                self.scripted.pipes.remove(handle);
                self.scripted
                    .outstanding
                    .retain(|_, outstanding| match &outstanding.op {
                        HostOp::Read { pipe, .. } | HostOp::Write { pipe, .. } => pipe != handle,
                        HostOp::Wait { child } => child != handle,
                        HostOp::Sleep { .. }
                        | HostOp::Stdin { .. }
                        | HostOp::Connect { .. }
                        | HostOp::Listen { .. }
                        | HostOp::Accept { .. }
                        | HostOp::Recv { .. }
                        | HostOp::Send { .. } => true,
                    });
                Ok(ProcReply::Done)
            }
            ProcRequest::Identity { child } => {
                let state = self
                    .scripted
                    .children
                    .get(child)
                    .ok_or_else(|| invalid("the child is closed"))?;
                Ok(ProcReply::Identity(Identity {
                    pid: state.pid,
                    start: state.start,
                    token: TOKEN.to_string(),
                }))
            }
            ProcRequest::Liveness { id } => Ok(ProcReply::Liveness(self.sim_liveness(id))),
            ProcRequest::Terminate { id } => {
                let liveness = self.sim_liveness(id);
                if liveness == Liveness::Unavailable {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "this host cannot tell whether the process is the one named",
                    ));
                }
                if liveness == Liveness::Live
                    && let Some(child) = self
                        .scripted
                        .children
                        .values_mut()
                        .find(|child| child.pid == id.pid)
                {
                    child.status = ExitStatus::Signaled(15);
                }
                Ok(ProcReply::Done)
            }
        }
    }

    fn sim_spawn(&mut self, spec: &SpawnSpec) -> ProcOutcome {
        let at = self
            .scripts
            .iter()
            .enumerate()
            .position(|(index, script)| {
                script.exe == spec.exe && !self.scripted.used.get(index).copied().unwrap_or(false)
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{}: no scripted process", spec.exe),
                )
            })?;
        self.scripted.used.resize(self.scripts.len(), false);
        self.scripted.used[at] = true;
        let script = self.scripts[at].clone();
        self.scripted.spawned += 1;
        let pid = if script.pid == 0 {
            FIRST_PID + self.scripted.spawned
        } else {
            script.pid
        };
        let child = self.sim_handle();
        let mut state = Child {
            pid,
            start: self.scripted.spawned,
            stdout: script
                .stdout
                .iter()
                .map(|c| c.as_bytes().to_vec())
                .collect(),
            stderr: script
                .stderr
                .iter()
                .map(|c| c.as_bytes().to_vec())
                .collect(),
            status: script
                .signal
                .map_or(ExitStatus::Exited(script.code), ExitStatus::Signaled),
            delay_ms: script.delay_ms,
            pipes: Vec::new(),
        };
        let mut pipe = |driver: &mut Self, mode: Stdio, entry: Pipe| -> Option<Handle> {
            (mode == Stdio::Piped).then(|| {
                let handle = driver.sim_handle();
                driver.scripted.pipes.insert(handle, entry);
                state.pipes.push(handle);
                handle
            })
        };
        let stdin = pipe(self, spec.stdin, Pipe::Input { child });
        let stdout = pipe(
            self,
            spec.stdout,
            Pipe::Output {
                child,
                stream: Stream::Stdout,
            },
        );
        let stderr = pipe(
            self,
            spec.stderr,
            Pipe::Output {
                child,
                stream: Stream::Stderr,
            },
        );
        if spec.stdout == Stdio::Inherit {
            for chunk in std::mem::take(&mut state.stdout) {
                self.stdout.extend_from_slice(&chunk);
            }
        }
        if spec.stderr == Stdio::Inherit {
            for chunk in std::mem::take(&mut state.stderr) {
                self.stderr.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
        self.scripted.children.insert(child, state);
        Ok(ProcReply::Spawned(Spawned {
            child,
            stdin,
            stdout,
            stderr,
        }))
    }

    fn sim_liveness(&self, id: &Identity) -> Liveness {
        if id.token != TOKEN {
            return Liveness::Unavailable;
        }
        match self
            .scripted
            .children
            .values()
            .find(|child| child.pid == id.pid)
        {
            None => Liveness::Gone,
            Some(child) if child.start == id.start => Liveness::Live,
            Some(_) => Liveness::Mismatched,
        }
    }

    pub(super) fn sim_handle(&mut self) -> Handle {
        self.scripted.next_handle += 1;
        self.scripted.next_handle
    }
}
