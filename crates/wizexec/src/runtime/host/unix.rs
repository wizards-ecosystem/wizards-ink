use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process, kill_process_group, waitid,
};
use rustix::time::Timespec;

use super::net::Net;
use super::{
    Completion, ExitStatus, HostOp, Identity, Liveness, OpId, Reply, SpawnSpec, Spawned, StdinRuns,
    Stdio, TERMINATE_GRACE, UNAVAILABLE, resolve_executable,
};
use crate::runtime::files::Handle;
use crate::runtime::network::{NetOutcome, NetRequest};
use crate::runtime::{READ_CHUNK, gone};

const TICK: Duration = Duration::from_millis(5);

#[derive(Default)]
pub(super) struct Os {
    next: Handle,
    pipes: BTreeMap<Handle, OwnedFd>,
    children: BTreeMap<Handle, Process>,
    pending: Vec<Pending>,
    stdin: Option<OwnedFd>,
    stdin_backlog: VecDeque<u8>,
    stdin_runs: StdinRuns,
    net: Net,
}

struct Process {
    child: Child,
    pid: Pid,
    exit_fd: Option<OwnedFd>,
}

enum Pending {
    Stdin {
        op: OpId,
        count: u64,
        until: Option<u8>,
        line: bool,
        bytes: Vec<u8>,
        runs: Vec<(u64, usize)>,
    },
    Read {
        op: OpId,
        pipe: Handle,
        buffer: Vec<u8>,
    },
    Write {
        op: OpId,
        pipe: Handle,
        bytes: Vec<u8>,
    },
    Wait {
        op: OpId,
        child: Handle,
    },
}

impl Pending {
    fn op(&self) -> OpId {
        match self {
            Self::Stdin { op, .. }
            | Self::Read { op, .. }
            | Self::Write { op, .. }
            | Self::Wait { op, .. } => *op,
        }
    }

    fn handle(&self) -> Handle {
        match self {
            Self::Stdin { .. } => 0,
            Self::Read { pipe, .. } | Self::Write { pipe, .. } => *pipe,
            Self::Wait { child, .. } => *child,
        }
    }
}

fn stdio(mode: Stdio) -> std::process::Stdio {
    match mode {
        Stdio::Inherit => std::process::Stdio::inherit(),
        Stdio::Piped => std::process::Stdio::piped(),
        Stdio::Null => std::process::Stdio::null(),
    }
}

fn nonblocking(fd: OwnedFd) -> io::Result<OwnedFd> {
    let flags = fcntl_getfl(&fd)?;
    fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?;
    Ok(fd)
}

/// The child's status once it has ended, read without reaping: the zombie keeps its process id, and so its group's, from reuse until `reap`.
fn exited(pid: Pid) -> io::Result<Option<ExitStatus>> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let Some(status) = waitid(WaitId::Pid(pid), options)? else {
        return Ok(None);
    };
    Ok(Some(
        match (status.exit_status(), status.terminating_signal()) {
            (Some(code), _) => ExitStatus::Exited(i64::from(code)),
            (None, Some(signal)) => ExitStatus::Signaled(i64::from(signal)),
            (None, None) => ExitStatus::Exited(-1),
        },
    ))
}

impl Os {
    pub(super) fn spawn(
        &mut self,
        spec: &SpawnSpec,
        base: Option<&std::path::Path>,
    ) -> io::Result<Spawned> {
        let mut command = Command::new(resolve_executable(&spec.exe, base)?);
        if let Some((name, rest)) = spec.argv.split_first() {
            command.arg0(name).args(rest);
        }
        command
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdin(stdio(spec.stdin))
            .stdout(stdio(spec.stdout))
            .stderr(stdio(spec.stderr))
            .process_group(0);
        #[cfg(target_os = "linux")]
        // SAFETY: the hook runs between fork and exec and makes one prctl system call.
        unsafe {
            command.pre_exec(|| {
                rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
                    .map_err(io::Error::from)
            });
        }
        let mut child = command.spawn()?;
        let pid = i32::try_from(child.id())
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other("the child's process id is out of range"))?;
        let streams = [
            child.stdin.take().map(OwnedFd::from),
            child.stdout.take().map(OwnedFd::from),
            child.stderr.take().map(OwnedFd::from),
        ];
        let mut handles = [None; 3];
        let mut failure = None;
        for (index, stream) in streams.into_iter().enumerate() {
            match stream.map(nonblocking).transpose() {
                Ok(fd) => handles[index] = fd.map(|fd| self.adopt_pipe(fd)),
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        if let Some(error) = failure {
            for handle in handles.into_iter().flatten() {
                self.pipes.remove(&handle);
            }
            end(child, pid);
            return Err(error);
        }
        let mut spawned = Spawned {
            child: 0,
            stdin: handles[0],
            stdout: handles[1],
            stderr: handles[2],
        };
        self.next += 1;
        spawned.child = self.next;
        self.children.insert(
            spawned.child,
            Process {
                child,
                pid,
                exit_fd: exit_fd(pid),
            },
        );
        Ok(spawned)
    }

    fn adopt_pipe(&mut self, fd: OwnedFd) -> Handle {
        self.next += 1;
        self.pipes.insert(self.next, fd);
        self.next
    }

    pub(super) fn close(&mut self, handle: Handle) {
        self.pending.retain(|pending| pending.handle() != handle);
        self.pipes.remove(&handle);
        if let Some(process) = self.children.remove(&handle) {
            end(process.child, process.pid);
        }
    }

    pub(super) fn start(&mut self, op: OpId, request: &HostOp) -> io::Result<Option<Reply>> {
        let pending = match request {
            HostOp::Stdin { count, until, line } => {
                if self.stdin.is_none() {
                    self.stdin = Some(io::stdin().as_fd().try_clone_to_owned()?);
                }
                Pending::Stdin {
                    op,
                    count: *count,
                    until: *until,
                    line: *line,
                    bytes: Vec::new(),
                    runs: Vec::new(),
                }
            }
            HostOp::Read { pipe, max } => {
                self.pipes.get(pipe).ok_or_else(|| gone(*pipe))?;
                Pending::Read {
                    op,
                    pipe: *pipe,
                    buffer: vec![0; (*max).min(READ_CHUNK) as usize],
                }
            }
            HostOp::Write { pipe, bytes } => {
                self.pipes.get(pipe).ok_or_else(|| gone(*pipe))?;
                Pending::Write {
                    op,
                    pipe: *pipe,
                    bytes: bytes.clone(),
                }
            }
            HostOp::Wait { child } => {
                self.children.get(child).ok_or_else(|| gone(*child))?;
                Pending::Wait { op, child: *child }
            }
            HostOp::Connect { .. }
            | HostOp::Listen { .. }
            | HostOp::Accept { .. }
            | HostOp::Recv { .. }
            | HostOp::Send { .. } => return self.net.start(op, request),
            HostOp::Sleep { .. } => unreachable!("timers belong to the engine"),
        };
        self.pending.push(pending);
        Ok(None)
    }

    pub(super) fn abandon(&mut self, op: OpId) {
        let mut kept = Vec::new();
        for pending in std::mem::take(&mut self.pending) {
            if pending.op() == op {
                if let Pending::Stdin { bytes, runs, .. } = pending {
                    self.restore_stdin(&runs, bytes);
                }
            } else {
                kept.push(pending);
            }
        }
        self.pending = kept;
        self.net.abandon(op);
    }

    /// A read still gathering its line gives back what it holds first, so it takes the restored octets in stream order.
    pub(super) fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        for pending in &mut self.pending {
            if let Pending::Stdin {
                bytes: held,
                runs: held_runs,
                ..
            } = pending
            {
                let held_runs = std::mem::take(held_runs);
                self.stdin_runs
                    .restore(&mut self.stdin_backlog, &held_runs, std::mem::take(held));
            }
        }
        self.stdin_runs
            .restore(&mut self.stdin_backlog, runs, bytes);
    }

    pub(super) fn pending(&self) -> usize {
        self.pending.len() + self.net.pending()
    }

    pub(super) fn open_handles(&self) -> usize {
        self.pipes.len() + self.children.len() + self.net.open_handles()
    }

    pub(super) fn network(&mut self, request: &NetRequest) -> NetOutcome {
        self.net.request(request)
    }

    pub(super) fn poll(&mut self, timeout: Option<Duration>) -> Vec<Completion> {
        let mut done = Vec::new();
        self.attempt(&mut done);
        self.net.attempt(&mut done);
        if !done.is_empty() || (self.pending() == 0 && timeout.is_none()) {
            return done;
        }
        let timeout = match (timeout, self.net.deadline()) {
            (Some(wait), Some(limit)) => Some(wait.min(limit)),
            (None, Some(limit)) => Some(limit),
            (wait, None) => wait,
        };
        let ticking = self.pending.iter().any(|pending| match pending {
            Pending::Wait { child, .. } => self.children[child].exit_fd.is_none(),
            _ => false,
        });
        let timeout = match (timeout, ticking) {
            (Some(wait), true) => Some(wait.min(TICK)),
            (None, true) => Some(TICK),
            (wait, false) => wait,
        };
        let limit = timeout.map(|wait| Timespec {
            tv_sec: wait.as_secs().try_into().unwrap_or(i64::MAX),
            tv_nsec: i64::from(wait.subsec_nanos()),
        });
        let mut watched: Vec<PollFd<'_>> = Vec::new();
        for pending in &self.pending {
            match pending {
                Pending::Stdin { .. } => {
                    if let Some(stdin) = &self.stdin {
                        watched.push(PollFd::new(stdin, PollFlags::IN));
                    }
                }
                Pending::Read { pipe, .. } => {
                    watched.push(PollFd::new(&self.pipes[pipe], PollFlags::IN));
                }
                Pending::Write { pipe, .. } => {
                    watched.push(PollFd::new(&self.pipes[pipe], PollFlags::OUT));
                }
                Pending::Wait { child, .. } => {
                    if let Some(fd) = &self.children[child].exit_fd {
                        watched.push(PollFd::new(fd, PollFlags::IN));
                    }
                }
            }
        }
        let wake = super::signals::wake_fd().map(|fd| {
            // SAFETY: the signal pipe's read end stays open for the life of the process.
            unsafe { BorrowedFd::borrow_raw(fd) }
        });
        if let Some(wake) = &wake {
            watched.push(PollFd::new(wake, PollFlags::IN));
        }
        self.net.watch(&mut watched);
        let _ = poll(&mut watched, limit.as_ref());
        drop(watched);
        super::signals::drain();
        self.attempt(&mut done);
        self.net.attempt(&mut done);
        done
    }

    fn attempt(&mut self, done: &mut Vec<Completion>) {
        let pending = std::mem::take(&mut self.pending);
        let mut stdin_active = false;
        for mut item in pending {
            let outcome = match &mut item {
                Pending::Stdin {
                    count,
                    until,
                    line,
                    bytes,
                    runs,
                    ..
                } => {
                    if stdin_active {
                        None
                    } else {
                        stdin_active = true;
                        self.attempt_stdin(*count, *until, *line, bytes, runs)
                    }
                }
                Pending::Read { pipe, buffer, .. } => match self.pipes.get(pipe) {
                    None => Some(Err(gone(*pipe))),
                    Some(fd) => match rustix::io::read(fd, &mut *buffer) {
                        Ok(count) => Some(Ok(Reply::Bytes(buffer[..count].to_vec()))),
                        Err(Errno::AGAIN | Errno::INTR) => None,
                        Err(error) => Some(Err(error.into())),
                    },
                },
                Pending::Write { pipe, bytes, .. } => match self.pipes.get(pipe) {
                    None => Some(Err(gone(*pipe))),
                    Some(fd) => match rustix::io::write(fd, bytes) {
                        Ok(count) => Some(Ok(Reply::Count(count as u64))),
                        Err(Errno::AGAIN | Errno::INTR) => None,
                        Err(error) => Some(Err(error.into())),
                    },
                },
                Pending::Wait { child, .. } => match self.children.get(child) {
                    None => Some(Err(gone(*child))),
                    Some(process) => match exited(process.pid) {
                        Ok(Some(found)) => Some(Ok(Reply::Exit(found))),
                        Ok(None) => None,
                        Err(error) => Some(Err(error)),
                    },
                },
            };
            match outcome {
                Some(result) => done.push(Completion {
                    op: item.op(),
                    result,
                }),
                None => self.pending.push(item),
            }
        }
    }

    fn attempt_stdin(
        &mut self,
        count: u64,
        until: Option<u8>,
        line: bool,
        bytes: &mut Vec<u8>,
        runs: &mut Vec<(u64, usize)>,
    ) -> Option<io::Result<Reply>> {
        let limit = if line {
            usize::MAX
        } else {
            usize::try_from(count).unwrap_or(usize::MAX)
        };
        let delimiter = if line { Some(b'\n') } else { until };
        if limit == 0 {
            return Some(Ok(Reply::Stdin {
                octets: Some(Vec::new()),
                runs: Vec::new(),
            }));
        }
        let mut read_once = false;
        loop {
            while let Some(byte) = self.stdin_backlog.pop_front() {
                self.stdin_runs.take(1, runs);
                bytes.push(byte);
                if bytes.len() == limit || delimiter == Some(byte) {
                    return Some(Ok(Reply::Stdin {
                        octets: Some(std::mem::take(bytes)),
                        runs: std::mem::take(runs),
                    }));
                }
            }
            if read_once {
                return None;
            }
            let input = self
                .stdin
                .as_ref()
                .expect("an open stdin for a pending read");
            let mut watched = [PollFd::new(input, PollFlags::IN)];
            let zero = Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            match poll(&mut watched, Some(&zero)) {
                Ok(0) | Err(Errno::INTR) => return None,
                Err(error) => return Some(Err(error.into())),
                Ok(_) => {}
            }
            let mut chunk = [0u8; 4096];
            let wanted = (limit - bytes.len()).min(chunk.len());
            match rustix::io::read(input, &mut chunk[..wanted]) {
                Ok(0) => {
                    let found = (!bytes.is_empty()).then(|| std::mem::take(bytes));
                    return Some(Ok(Reply::Stdin {
                        octets: found,
                        runs: std::mem::take(runs),
                    }));
                }
                Ok(read) => {
                    self.stdin_backlog.extend(&chunk[..read]);
                    read_once = true;
                }
                Err(Errno::AGAIN | Errno::INTR) => return None,
                Err(error) => return Some(Err(error.into())),
            }
        }
    }

    pub(super) fn identity(&mut self, child: Handle) -> io::Result<Identity> {
        let process = self.children.get(&child).ok_or_else(|| gone(child))?;
        let pid = process.pid.as_raw_nonzero().get();
        Ok(Identity {
            pid: i64::from(pid),
            ..start_of(pid).unwrap_or(Identity {
                pid: 0,
                start: 0,
                token: UNAVAILABLE.to_string(),
            })
        })
    }

    pub(super) fn liveness(id: &Identity) -> Liveness {
        if id.token == UNAVAILABLE {
            return Liveness::Unavailable;
        }
        let Ok(pid) = i32::try_from(id.pid) else {
            return Liveness::Gone;
        };
        #[cfg(target_os = "macos")]
        return match mac_start_of(pid) {
            Ok(Some(found)) if found.token == id.token && found.start == id.start => Liveness::Live,
            Ok(Some(_)) => Liveness::Mismatched,
            Ok(None) => Liveness::Gone,
            Err(_) => Liveness::Unavailable,
        };
        #[cfg(not(target_os = "macos"))]
        match start_of(pid) {
            Some(found) if found.token == id.token && found.start == id.start => Liveness::Live,
            Some(_) => Liveness::Mismatched,
            None if cfg!(target_os = "linux") => Liveness::Gone,
            None => Liveness::Unavailable,
        }
    }

    pub(super) fn terminate(id: &Identity) -> io::Result<()> {
        let pid = i32::try_from(id.pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))?;
        kill_process(pid, Signal::TERM).map_err(io::Error::from)
    }

    pub(super) fn finish(&mut self) {
        self.pending.clear();
        self.stdin = None;
        self.net.finish();
        self.pipes.clear();
        let children = std::mem::take(&mut self.children);
        for process in children.values() {
            let _ = kill_process_group(process.pid, Signal::TERM);
        }
        let deadline = Instant::now() + TERMINATE_GRACE;
        for (_, process) in children {
            reap(process.child, process.pid, deadline);
        }
    }
}

#[cfg(target_os = "linux")]
fn exit_fd(pid: Pid) -> Option<OwnedFd> {
    rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).ok()
}

#[cfg(not(target_os = "linux"))]
fn exit_fd(_: Pid) -> Option<OwnedFd> {
    None
}

/// The process's start time and boot, which together name it across pid reuse; `None` when it is gone or a zombie.
#[cfg(target_os = "linux")]
fn start_of(pid: i32) -> Option<Identity> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 1..)?
        .split_whitespace()
        .collect();
    if fields.first() == Some(&"Z") || fields.first() == Some(&"X") {
        return None;
    }
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(Identity {
        pid: i64::from(pid),
        start: fields.get(19)?.parse().ok()?,
        token: boot.trim().to_string(),
    })
}

#[cfg(target_os = "macos")]
fn start_of(pid: i32) -> Option<Identity> {
    mac_start_of(pid).ok().flatten()
}

#[cfg(target_os = "macos")]
fn mac_start_of(pid: i32) -> io::Result<Option<Identity>> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).unwrap();
    // SAFETY: `info` has exactly the size requested and is read only after a full result.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        // SAFETY: signal 0 checks whether the pid still exists without changing it.
        if unsafe { libc::kill(pid, 0) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(None);
            }
            return Err(error);
        }
        return Err(io::Error::other(
            "the host did not return the process identity",
        ));
    }
    // SAFETY: `proc_pidinfo` wrote the whole `proc_bsdinfo` structure.
    let info = unsafe { info.assume_init() };
    if info.pbi_status == libc::SZOMB {
        return Ok(None);
    }
    if info.pbi_pid != u32::try_from(pid).unwrap() {
        return Err(io::Error::other(
            "the host returned another process identity",
        ));
    }
    let start = info
        .pbi_start_tvsec
        .checked_mul(1_000_000)
        .and_then(|seconds| seconds.checked_add(info.pbi_start_tvusec))
        .and_then(|microseconds| i64::try_from(microseconds).ok())
        .ok_or_else(|| io::Error::other("the process start time is out of range"))?;
    let mut boot = [0u8; 64];
    let mut length = boot.len();
    // SAFETY: the name is NUL terminated, and `length` describes the writable buffer.
    if unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            boot.as_mut_ptr().cast(),
            &raw mut length,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let token = boot
        .get(..length)
        .and_then(|bytes| bytes.split(|byte| *byte == 0).next())
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or_else(|| io::Error::other("the boot token is invalid"))?
        .to_owned();
    if token.is_empty() {
        return Err(io::Error::other("the boot token is empty"));
    }
    Ok(Some(Identity {
        pid: i64::from(pid),
        start,
        token,
    }))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn start_of(_: i32) -> Option<Identity> {
    None
}

/// Terminates the child's process group, escalates to a kill after the grace, and reaps the leader.
fn end(child: Child, pid: Pid) {
    let _ = kill_process_group(pid, Signal::TERM);
    reap(child, pid, Instant::now() + TERMINATE_GRACE);
}

/// Kills a terminated group once its leader has ended or `deadline` passes, and reaps the leader last, so the group's id is its own until then.
fn reap(mut child: Child, pid: Pid, deadline: Instant) {
    while Instant::now() < deadline && matches!(exited(pid), Ok(None)) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = kill_process_group(pid, Signal::KILL);
    let _ = child.wait();
}
