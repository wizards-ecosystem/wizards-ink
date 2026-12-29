use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{OsStr, c_void};
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, FILETIME, GENERIC_READ,
    GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
    ReadFile, WriteFile,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, GetOverlappedResult, GetQueuedCompletionStatusEx,
    OVERLAPPED, OVERLAPPED_ENTRY,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, GetProcessId, GetProcessTimes, InitializeProcThreadAttributeList,
    OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

use super::net::Net;
use super::{
    Completion, ExitStatus, HostOp, Identity, Liveness, OpId, Reply, SpawnSpec, Spawned, StdinRuns,
    Stdio, TERMINATE_GRACE, UNAVAILABLE, resolve_executable,
};
use crate::runtime::files::Handle;
use crate::runtime::network::{NetOutcome, NetRequest};
use crate::runtime::{READ_CHUNK, gone};

/// The port's completion keys; a pipe's key is its handle number, which is below them all.
pub(super) const WAKE_KEY: usize = 1 << 60;
pub(super) const NET_KEY: usize = 1 << 61;
const JOB_KEY: usize = 1 << 62;
/// A job's exit packet is not guaranteed, so a wait on a child looks again this often.
const WAIT_TICK: Duration = Duration::from_millis(50);
const TOKEN: &str = "windows";
const ENTRIES: usize = 32;
static PIPES: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(super) struct Os {
    next: Handle,
    port: Option<OwnedHandle>,
    pipes: BTreeMap<Handle, OwnedHandle>,
    children: BTreeMap<Handle, Process>,
    inflight: HashMap<usize, Box<Inflight>>,
    waits: Vec<(OpId, Handle)>,
    stdin_backlog: VecDeque<u8>,
    stdin_runs: StdinRuns,
    net: Net,
}

impl Drop for Os {
    // A run that unwound past `finish` may still have operations writing into their buffers.
    fn drop(&mut self) {
        self.finish();
        if let Some(port) = &self.port {
            super::signals::clear_wake_port(raw(port) as isize);
        }
    }
}

struct Process {
    process: OwnedHandle,
    job: OwnedHandle,
}

#[repr(C)]
struct Inflight {
    overlapped: OVERLAPPED,
    handle: usize,
    pipe: Handle,
    op: Option<OpId>,
    writing: bool,
    buffer: Vec<u8>,
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle()
}

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

fn last_code() -> u32 {
    last_error().raw_os_error().unwrap_or(0) as u32
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    // SAFETY: the system just returned this handle and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

fn inheritable() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    }
}

fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<u16> = text.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a process argument cannot contain NUL",
        ));
    }
    units.push(0);
    Ok(units)
}

fn quoted(argument: &str, line: &mut String) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\x0b', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            other => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(other);
                backslashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

fn environment(env: &[(String, String)]) -> Vec<u16> {
    let mut sorted: Vec<&(String, String)> = env.iter().collect();
    sorted.sort_by_key(|(name, _)| name.to_uppercase());
    let mut block = Vec::new();
    for (name, value) in sorted {
        block.extend(format!("{name}={value}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    if env.is_empty() {
        block.push(0);
    }
    block
}

fn duplicate_inheritable(handle: HANDLE) -> io::Result<OwnedHandle> {
    let mut copy: HANDLE = null_mut();
    // SAFETY: both process handles are the current process pseudo handle and `copy` receives the duplicate.
    check(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle,
            GetCurrentProcess(),
            &raw mut copy,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    })?;
    owned(copy)
}

fn null_device() -> io::Result<OwnedHandle> {
    let name = wide(OsStr::new("NUL"))?;
    let attributes = inheritable();
    // SAFETY: `name` is NUL terminated and `attributes` outlives the call.
    owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &raw const attributes,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    })
}

fn inherited(standard: u32) -> io::Result<OwnedHandle> {
    // SAFETY: querying a standard handle has no preconditions.
    let handle = unsafe { GetStdHandle(standard) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return null_device();
    }
    duplicate_inheritable(handle)
}

fn exit_code(process: HANDLE) -> io::Result<i64> {
    let mut code = 0u32;
    // SAFETY: `process` is a live process handle and `code` receives the result.
    check(unsafe { GetExitCodeProcess(process, &raw mut code) })?;
    Ok(i64::from(code))
}

fn has_exited(process: HANDLE) -> bool {
    // SAFETY: `process` is a live process handle; a zero wait only tests it.
    unsafe { WaitForSingleObject(process, 0) == WAIT_OBJECT_0 }
}

fn creation_time(process: HANDLE) -> io::Result<i64> {
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the four outputs are valid for writes and `process` is a live handle.
    check(unsafe { GetProcessTimes(process, created, exited, kernel, user) })?;
    Ok((i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime))
}

fn timeout_ms(timeout: Option<Duration>) -> u32 {
    timeout.map_or(u32::MAX, |wait| {
        u32::try_from(wait.as_micros().div_ceil(1000))
            .map_or(u32::MAX - 1, |ms| ms.min(u32::MAX - 1))
    })
}

impl Os {
    fn port(&mut self) -> io::Result<HANDLE> {
        if self.port.is_none() {
            // SAFETY: creating a new completion port takes no existing handle.
            self.port = Some(owned(unsafe {
                CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1)
            })?);
            super::signals::set_wake_port(raw(self.port.as_ref().expect("just created")) as isize);
        }
        Ok(raw(self.port.as_ref().expect("the port was just created")))
    }

    /// Our overlapped end of a pipe and the child's inheritable end, which `reading` says we read from.
    fn pipe_pair(reading: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
        let name = format!(
            r"\\.\pipe\wizzy-{}-{}",
            std::process::id(),
            PIPES.fetch_add(1, Ordering::Relaxed)
        );
        let name = wide(OsStr::new(&name))?;
        let direction = if reading {
            PIPE_ACCESS_INBOUND
        } else {
            PIPE_ACCESS_OUTBOUND
        };
        // SAFETY: `name` is NUL terminated; the default security descriptor is not inheritable.
        let ours = owned(unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                direction | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                null(),
            )
        })?;
        let attributes = inheritable();
        // SAFETY: `name` is NUL terminated and `attributes` outlives the call.
        let theirs = owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                if reading { GENERIC_WRITE } else { GENERIC_READ },
                0,
                &raw const attributes,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        })?;
        Ok((ours, theirs))
    }

    fn adopt_pipe(&mut self, handle: OwnedHandle) -> io::Result<Handle> {
        let port = self.port()?;
        self.next += 1;
        // SAFETY: both handles are live; the key is this pipe's number.
        let attached = unsafe { CreateIoCompletionPort(raw(&handle), port, self.next as usize, 0) };
        if attached.is_null() {
            return Err(last_error());
        }
        self.pipes.insert(self.next, handle);
        Ok(self.next)
    }

    pub(super) fn spawn(
        &mut self,
        spec: &SpawnSpec,
        base: Option<&std::path::Path>,
    ) -> io::Result<Spawned> {
        let exe = resolve_executable(&spec.exe, base)?;
        let application = wide(exe.as_os_str())?;
        let mut command_line = command_line(spec)?;
        let env = environment(&spec.env);
        let directory = wide(std::path::absolute(&spec.cwd)?.as_os_str())?;

        let mut ours: [Option<OwnedHandle>; 3] = [None, None, None];
        let mut theirs: Vec<OwnedHandle> = Vec::new();
        for (index, mode) in [spec.stdin, spec.stdout, spec.stderr]
            .into_iter()
            .enumerate()
        {
            let standard = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE][index];
            theirs.push(
                match mode {
                    Stdio::Inherit => inherited(standard),
                    Stdio::Null => null_device(),
                    Stdio::Piped => {
                        let (server, client) = Self::pipe_pair(index != 0).map_err(|error| {
                            io::Error::new(error.kind(), format!("child pipe {index}: {error}"))
                        })?;
                        ours[index] = Some(server);
                        Ok(client)
                    }
                }
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("child stream {index}: {error}"))
                })?,
            );
        }

        let port = self
            .port()
            .map_err(|error| io::Error::new(error.kind(), format!("child port: {error}")))?;
        let job = kill_on_close_job(port)
            .map_err(|error| io::Error::new(error.kind(), format!("child job: {error}")))?;

        let mut inherited_handles: Vec<HANDLE> = theirs.iter().map(raw).collect();
        inherited_handles.sort_unstable();
        inherited_handles.dedup();
        let mut storage = Vec::new();
        let attributes = attribute_list(&mut storage, &inherited_handles, raw(&job))
            .map_err(|error| io::Error::new(error.kind(), format!("child attributes: {error}")))?;
        let list = attributes.0;

        // SAFETY: plain data, zero is every field unset.
        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = raw(&theirs[0]);
        startup.StartupInfo.hStdOutput = raw(&theirs[1]);
        startup.StartupInfo.hStdError = raw(&theirs[2]);
        startup.lpAttributeList = list;
        // SAFETY: plain data, filled by the call.
        let mut information: PROCESS_INFORMATION = unsafe { zeroed() };
        // SAFETY: every pointer names a NUL terminated buffer that outlives the call.
        check(unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env.as_ptr().cast(),
                directory.as_ptr(),
                (&raw const startup).cast(),
                &raw mut information,
            )
        })
        .map_err(|error| io::Error::new(error.kind(), format!("child creation: {error}")))?;
        drop(attributes);
        let process = owned(information.hProcess)
            .map_err(|error| io::Error::new(error.kind(), format!("child process: {error}")))?;
        drop(
            owned(information.hThread)
                .map_err(|error| io::Error::new(error.kind(), format!("child thread: {error}")))?,
        );
        drop(theirs);

        let mut handles = [None; 3];
        let mut failure = None;
        for (index, server) in ours.into_iter().enumerate() {
            match server
                .map(|server| self.adopt_pipe(server))
                .transpose()
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("child pipe {index}: {error}"))
                }) {
                Ok(handle) => handles[index] = handle,
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        if let Some(error) = failure {
            for handle in handles.into_iter().flatten() {
                self.pipes.remove(&handle);
            }
            terminate_and_wait(&job, &process);
            return Err(error);
        }
        self.next += 1;
        let child = self.next;
        self.children.insert(child, Process { process, job });
        Ok(Spawned {
            child,
            stdin: handles[0],
            stdout: handles[1],
            stderr: handles[2],
        })
    }

    pub(super) fn close(&mut self, handle: Handle) {
        self.waits.retain(|(_, child)| *child != handle);
        for inflight in self.inflight.values_mut().filter(|i| i.pipe == handle) {
            inflight.op = None;
            cancel(inflight);
        }
        self.pipes.remove(&handle);
        if let Some(process) = self.children.remove(&handle) {
            terminate_and_wait(&process.job, &process.process);
        }
    }

    pub(super) fn start(&mut self, op: OpId, request: &HostOp) -> io::Result<Option<Reply>> {
        match request {
            HostOp::Stdin { count, until, line } => {
                use std::io::{BufRead as _, Read as _};
                let limit = if *line {
                    usize::MAX
                } else {
                    usize::try_from(*count).unwrap_or(usize::MAX)
                };
                let mut runs = Vec::new();
                if limit == 0 {
                    return Ok(Some(Reply::Stdin {
                        octets: Some(Vec::new()),
                        runs,
                    }));
                }
                let mut bytes = Vec::new();
                let marker = if *line { Some(b'\n') } else { *until };
                while bytes.len() < limit {
                    if let Some(byte) = self.stdin_backlog.pop_front() {
                        self.stdin_runs.take(1, &mut runs);
                        bytes.push(byte);
                        if marker == Some(byte) {
                            break;
                        }
                        continue;
                    }
                    let mut input = std::io::stdin().lock().take((limit - bytes.len()) as u64);
                    let read = match marker {
                        Some(byte) => input.read_until(byte, &mut bytes)?,
                        None => input.read_to_end(&mut bytes)?,
                    };
                    self.stdin_runs.take(read, &mut runs);
                    if read == 0 || marker.is_none() || bytes.last() == marker.as_ref() {
                        break;
                    }
                }
                Ok(Some(Reply::Stdin {
                    octets: (!bytes.is_empty()).then_some(bytes),
                    runs,
                }))
            }
            HostOp::Read { pipe, max } => {
                let buffer = vec![0; (*max).min(READ_CHUNK) as usize];
                self.transfer(op, *pipe, false, buffer)
            }
            HostOp::Write { pipe, bytes } => self.transfer(op, *pipe, true, bytes.clone()),
            HostOp::Wait { child } => {
                let process = self.children.get(child).ok_or_else(|| gone(*child))?;
                if has_exited(raw(&process.process)) {
                    return exit_code(raw(&process.process))
                        .map(|code| Some(Reply::Exit(ExitStatus::Exited(code))));
                }
                self.waits.push((op, *child));
                Ok(None)
            }
            HostOp::Connect { .. }
            | HostOp::Listen { .. }
            | HostOp::Accept { .. }
            | HostOp::Recv { .. }
            | HostOp::Send { .. } => {
                let port = self.port()?;
                self.net.start(port, op, request)
            }
            HostOp::Sleep { .. } => unreachable!("timers belong to the engine"),
        }
    }

    pub(super) fn restore_stdin(&mut self, runs: &[(u64, usize)], bytes: Vec<u8>) {
        self.stdin_runs
            .restore(&mut self.stdin_backlog, runs, bytes);
    }

    fn transfer(
        &mut self,
        op: OpId,
        pipe: Handle,
        writing: bool,
        buffer: Vec<u8>,
    ) -> io::Result<Option<Reply>> {
        let handle = raw(self.pipes.get(&pipe).ok_or_else(|| gone(pipe))?);
        if writing && buffer.is_empty() {
            return Ok(Some(Reply::Count(0)));
        }
        let mut inflight = Box::new(Inflight {
            // SAFETY: an OVERLAPPED of zeros is the documented initial state.
            overlapped: unsafe { zeroed() },
            handle: handle as usize,
            pipe,
            op: Some(op),
            writing,
            buffer,
        });
        let length = inflight.buffer.len() as u32;
        let data = inflight.buffer.as_mut_ptr();
        let overlapped: *mut OVERLAPPED = &raw mut inflight.overlapped;
        // SAFETY: the buffer and the OVERLAPPED live in the boxed record, which `inflight` keeps until the packet.
        let started = unsafe {
            if writing {
                WriteFile(handle, data, length, null_mut(), overlapped)
            } else {
                ReadFile(handle, data.cast(), length, null_mut(), overlapped)
            }
        };
        if started == 0 {
            let error = last_code();
            if error == ERROR_BROKEN_PIPE && !writing {
                return Ok(Some(Reply::Bytes(Vec::new())));
            }
            if error != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
        }
        self.inflight
            .insert(&raw const inflight.overlapped as usize, inflight);
        Ok(None)
    }

    pub(super) fn abandon(&mut self, op: OpId) {
        self.net.abandon(op);
        self.waits.retain(|(wait, _)| *wait != op);
        for inflight in self.inflight.values_mut().filter(|i| i.op == Some(op)) {
            inflight.op = None;
            cancel(inflight);
        }
    }

    pub(super) fn pending(&self) -> usize {
        self.waits.len()
            + self.inflight.values().filter(|i| i.op.is_some()).count()
            + self.net.pending()
    }

    pub(super) fn open_handles(&self) -> usize {
        self.pipes.len() + self.children.len() + self.net.open_handles()
    }

    pub(super) fn network(&mut self, request: &NetRequest) -> NetOutcome {
        self.net.request(request)
    }

    pub(super) fn poll(&mut self, timeout: Option<Duration>) -> Vec<Completion> {
        let mut done = Vec::new();
        self.check_waits(&mut done);
        if self.port.is_none() && timeout.is_none() {
            return done;
        }
        let Ok(port) = self.port() else {
            if let Some(wait) = timeout {
                std::thread::sleep(wait);
            }
            return done;
        };
        self.net.attempt(port, &mut done);
        let limit = match (timeout, self.net.deadline()) {
            (Some(wait), Some(limit)) => Some(wait.min(limit)),
            (None, Some(limit)) => Some(limit),
            (wait, None) => wait,
        };
        let wait = if !done.is_empty() {
            Some(Duration::ZERO)
        } else if self.waits.is_empty() {
            limit
        } else {
            Some(limit.map_or(WAIT_TICK, |wait| wait.min(WAIT_TICK)))
        };
        // SAFETY: plain data, filled by the call.
        let mut entries: [OVERLAPPED_ENTRY; ENTRIES] = unsafe { zeroed() };
        let mut removed = 0u32;
        // SAFETY: `entries` holds `ENTRIES` records and the port is live.
        let dequeued = unsafe {
            GetQueuedCompletionStatusEx(
                port,
                entries.as_mut_ptr(),
                ENTRIES as u32,
                &raw mut removed,
                timeout_ms(wait),
                0,
            )
        };
        if dequeued != 0 {
            for entry in &entries[..removed as usize] {
                let overlapped = entry.lpOverlapped as usize;
                match entry.lpCompletionKey {
                    WAKE_KEY | JOB_KEY => {}
                    NET_KEY => self.net.complete(port, overlapped, &mut done),
                    _ => {
                        if let Some(inflight) = self.inflight.remove(&overlapped)
                            && let Some(completion) = finish(&inflight)
                        {
                            done.push(completion);
                        }
                    }
                }
            }
        }
        self.check_waits(&mut done);
        self.net.attempt(port, &mut done);
        done
    }

    fn check_waits(&mut self, done: &mut Vec<Completion>) {
        self.waits.retain(|(op, child)| {
            let Some(process) = self.children.get(child) else {
                done.push(Completion {
                    op: *op,
                    result: Err(gone(*child)),
                });
                return false;
            };
            if !has_exited(raw(&process.process)) {
                return true;
            }
            done.push(Completion {
                op: *op,
                result: exit_code(raw(&process.process))
                    .map(|code| Reply::Exit(ExitStatus::Exited(code))),
            });
            false
        });
    }

    pub(super) fn identity(&mut self, child: Handle) -> io::Result<Identity> {
        let process = self.children.get(&child).ok_or_else(|| gone(child))?;
        let handle = raw(&process.process);
        // SAFETY: `handle` is a live process handle.
        let pid = unsafe { GetProcessId(handle) };
        Ok(Identity {
            pid: i64::from(pid),
            start: creation_time(handle)?,
            token: TOKEN.to_string(),
        })
    }

    pub(super) fn liveness(id: &Identity) -> Liveness {
        if id.token == UNAVAILABLE {
            return Liveness::Unavailable;
        }
        if id.token != TOKEN {
            return Liveness::Mismatched;
        }
        let Ok(pid) = u32::try_from(id.pid) else {
            return Liveness::Gone;
        };
        // SAFETY: opening a process by number has no preconditions.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        let Ok(process) = owned(handle) else {
            return if last_code() == ERROR_INVALID_PARAMETER {
                Liveness::Gone
            } else {
                Liveness::Unavailable
            };
        };
        if has_exited(raw(&process)) {
            return Liveness::Gone;
        }
        match creation_time(raw(&process)) {
            Ok(start) if start == id.start => Liveness::Live,
            Ok(_) => Liveness::Mismatched,
            Err(_) => Liveness::Unavailable,
        }
    }

    pub(super) fn terminate(id: &Identity) -> io::Result<()> {
        let pid = u32::try_from(id.pid)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))?;
        // SAFETY: opening a process by number has no preconditions.
        let process = owned(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) })?;
        // SAFETY: `process` is a live handle opened for termination.
        check(unsafe { TerminateProcess(raw(&process), 1) })
    }

    pub(super) fn finish(&mut self) {
        self.net.finish();
        self.waits.clear();
        for inflight in self.inflight.values_mut() {
            inflight.op = None;
            cancel(inflight);
        }
        let children = std::mem::take(&mut self.children);
        for process in children.values() {
            terminate_job(&process.job);
        }
        let deadline = Instant::now() + TERMINATE_GRACE;
        for process in children.values() {
            await_exit(&process.process, deadline);
        }
        drop(children);
        self.pipes.clear();
        self.drain();
    }

    /// The system writes into an operation's buffer until it reports the operation, so frees wait for the report.
    fn drain(&mut self) {
        let Some(port) = self.port.as_ref().map(raw) else {
            return;
        };
        let deadline = Instant::now() + TERMINATE_GRACE * 4;
        while !self.inflight.is_empty() || self.net.in_flight() > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            // SAFETY: plain data, filled by the call.
            let mut entries: [OVERLAPPED_ENTRY; ENTRIES] = unsafe { zeroed() };
            let mut removed = 0u32;
            // SAFETY: `entries` holds `ENTRIES` records and the port is live.
            let dequeued = unsafe {
                GetQueuedCompletionStatusEx(
                    port,
                    entries.as_mut_ptr(),
                    ENTRIES as u32,
                    &raw mut removed,
                    timeout_ms(Some(left)),
                    0,
                )
            };
            if dequeued == 0 {
                break;
            }
            for entry in &entries[..removed as usize] {
                let overlapped = entry.lpOverlapped as usize;
                match entry.lpCompletionKey {
                    WAKE_KEY | JOB_KEY => {}
                    NET_KEY => self.net.discard(overlapped),
                    _ => {
                        self.inflight.remove(&overlapped);
                    }
                }
            }
        }
        for (_, leaked) in std::mem::take(&mut self.inflight) {
            std::mem::forget(leaked);
        }
        self.net.forget();
    }
}

fn command_line(spec: &SpawnSpec) -> io::Result<Vec<u16>> {
    let mut line = String::new();
    let argv: Vec<&str> = if spec.argv.is_empty() {
        vec![spec.exe.as_str()]
    } else {
        spec.argv.iter().map(String::as_str).collect()
    };
    for (index, argument) in argv.iter().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        quoted(argument, &mut line);
    }
    wide(OsStr::new(&line))
}

/// A job that ends every process in it when its last handle closes, and reports their exits to the port.
fn kill_on_close_job(port: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: a nameless job object with default security.
    let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
    // SAFETY: plain data, zero is every flag clear.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` is the structure the information class names.
    check(unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    let association = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: JOB_KEY as *mut c_void,
        CompletionPort: port,
    };
    // SAFETY: `association` is the structure the information class names.
    check(unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectAssociateCompletionPortInformation,
            (&raw const association).cast(),
            size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
        )
    })?;
    Ok(job)
}

/// The attribute list that limits a child's inherited handles to `inherited` and starts it inside `job`; `storage` holds it and outlives the guard.
fn attribute_list(
    storage: &mut Vec<u64>,
    inherited: &[HANDLE],
    job: HANDLE,
) -> io::Result<AttributeList> {
    let mut size = 0usize;
    // SAFETY: a null list asks for the size the two attributes need.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &raw mut size) };
    if size == 0 || last_code() != ERROR_INSUFFICIENT_BUFFER {
        return Err(last_error());
    }
    *storage = vec![0u64; size.div_ceil(size_of::<u64>())];
    let list = storage.as_mut_ptr().cast();
    // SAFETY: `list` has the size the system asked for, aligned to eight bytes.
    check(unsafe { InitializeProcThreadAttributeList(list, 2, 0, &raw mut size) })?;
    let attributes = AttributeList(list);
    // SAFETY: the handle array outlives the process creation.
    check(unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_ptr().cast(),
            std::mem::size_of_val(inherited),
            null_mut(),
            null(),
        )
    })?;
    // SAFETY: the job handle is copied into the list by the call.
    check(unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            (&raw const job).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        )
    })?;
    Ok(attributes)
}

struct AttributeList(*mut c_void);

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialized and is deleted once, before its storage drops.
        unsafe { windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList(self.0) };
    }
}

fn cancel(inflight: &mut Inflight) {
    // SAFETY: the handle and the OVERLAPPED belong to a live operation; failure means it already completed.
    unsafe { CancelIoEx(inflight.handle as HANDLE, &raw const inflight.overlapped) };
}

fn finish(inflight: &Inflight) -> Option<Completion> {
    let op = inflight.op?;
    let mut count = 0u32;
    // SAFETY: the operation was reported complete, so its handle and OVERLAPPED are valid.
    let ok = unsafe {
        GetOverlappedResult(
            inflight.handle as HANDLE,
            &raw const inflight.overlapped,
            &raw mut count,
            0,
        )
    };
    let result = if ok != 0 {
        Ok(if inflight.writing {
            Reply::Count(u64::from(count))
        } else {
            Reply::Bytes(inflight.buffer[..count as usize].to_vec())
        })
    } else {
        let error = last_code();
        if error == ERROR_BROKEN_PIPE && !inflight.writing {
            Ok(Reply::Bytes(Vec::new()))
        } else if error == ERROR_OPERATION_ABORTED {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Err(io::Error::from_raw_os_error(error as i32))
        }
    };
    Some(Completion { op, result })
}

/// Kills everything in the job, which is the only escalation Windows offers, and waits for the leader.
fn terminate_and_wait(job: &OwnedHandle, process: &OwnedHandle) {
    terminate_job(job);
    await_exit(process, Instant::now() + TERMINATE_GRACE);
}

fn terminate_job(job: &OwnedHandle) {
    // SAFETY: the job handle is live; its processes end with exit code 1.
    unsafe { TerminateJobObject(raw(job), 1) };
}

fn await_exit(process: &OwnedHandle, deadline: Instant) {
    let left = timeout_ms(Some(deadline.saturating_duration_since(Instant::now())));
    // SAFETY: the process handle is live; the wait only observes it.
    unsafe { WaitForSingleObject(raw(process), left) };
}
