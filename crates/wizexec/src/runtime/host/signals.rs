use std::io;
use std::sync::atomic::{AtomicU8, Ordering};

use super::HostSignal;

const INTERRUPT: u8 = 1;
const TERMINATE: u8 = 2;
pub const INTERRUPT_EXIT: u8 = 130;

static PENDING: AtomicU8 = AtomicU8::new(0);

/// Records a signal for the next `take` and wakes a blocked wait; a second interrupt before that ends the process at once.
pub fn deliver(signal: HostSignal) {
    match signal {
        HostSignal::Interrupt => {
            if PENDING.fetch_or(INTERRUPT, Ordering::SeqCst) & INTERRUPT != 0 {
                os::exit_now(INTERRUPT_EXIT);
            }
        }
        HostSignal::Terminate => {
            PENDING.fetch_or(TERMINATE, Ordering::SeqCst);
        }
    }
    os::wake();
}

pub fn take() -> Option<HostSignal> {
    if !pending() {
        return None;
    }
    let (bit, signal) = if PENDING.load(Ordering::SeqCst) & INTERRUPT != 0 {
        (INTERRUPT, HostSignal::Interrupt)
    } else {
        (TERMINATE, HostSignal::Terminate)
    };
    (PENDING.fetch_and(!bit, Ordering::SeqCst) & bit != 0).then_some(signal)
}

pub fn pending() -> bool {
    PENDING.load(Ordering::SeqCst) != 0
}

/// Routes `SIGINT` and `CTRL_C` to `Interrupt`, `SIGTERM` and `CTRL_BREAK` to `Terminate`, and ignores `SIGPIPE`.
pub fn install() -> io::Result<()> {
    os::install()
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub use os::{Foreground, foreground};
#[cfg(windows)]
pub(super) use os::{clear_wake_port, set_wake_port};
#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) use os::{drain, wake_fd};

#[cfg(all(unix, not(target_family = "wasm")))]
mod os {
    use std::io::{self, IsTerminal};
    use std::sync::atomic::{AtomicI32, Ordering};

    use rustix::process::{Pid, getpgid, getpgrp, getpid, getppid};

    use super::{HostSignal, deliver};

    static WAKE_READ: AtomicI32 = AtomicI32::new(-1);
    static WAKE_WRITE: AtomicI32 = AtomicI32::new(-1);

    #[derive(Debug)]
    pub struct Foreground(Option<Pid>);

    /// Borrow the controlling terminal only from a launcher that owns it.
    pub fn foreground() -> io::Result<Foreground> {
        if io::stdin().is_terminal()
            && getpgrp() == getpid()
            && let Some(parent) = getppid()
        {
            let group = getpgid(Some(parent))?;
            if controlling_group() == Some(group) && group != getpgrp() {
                give_terminal(getpgrp())?;
                return Ok(Foreground(Some(group)));
            }
        }
        Ok(Foreground(None))
    }

    impl Drop for Foreground {
        fn drop(&mut self) {
            if let Some(previous) = self.0
                && controlling_group() == Some(getpgrp())
            {
                let _ = give_terminal(previous);
            }
        }
    }

    fn controlling_group() -> Option<Pid> {
        // SAFETY: tcgetpgrp only inspects the standard input descriptor.
        let raw = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
        Pid::from_raw(raw.max(0))
    }

    fn give_terminal(group: Pid) -> io::Result<()> {
        // SAFETY: only the calling thread masks SIGTTOU for the handoff. Both signal
        // sets have storage for the whole call and the old mask is restored on error.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            let mut old: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&raw mut set);
            libc::sigaddset(&raw mut set, libc::SIGTTOU);
            let block = libc::pthread_sigmask(libc::SIG_BLOCK, &raw const set, &raw mut old);
            if block != 0 {
                return Err(io::Error::from_raw_os_error(block));
            }
            let rc = libc::tcsetpgrp(libc::STDIN_FILENO, group.as_raw_pid());
            let error = (rc != 0).then(io::Error::last_os_error);
            let restore =
                libc::pthread_sigmask(libc::SIG_SETMASK, &raw const old, std::ptr::null_mut());
            if restore != 0 {
                return Err(io::Error::from_raw_os_error(restore));
            }
            error.map_or(Ok(()), Err)
        }
    }

    /// The read end of the pipe a delivered signal writes to; a blocked wait polls it with its own descriptors.
    pub(crate) fn wake_fd() -> Option<i32> {
        Some(WAKE_READ.load(Ordering::SeqCst)).filter(|fd| *fd >= 0)
    }

    pub(crate) fn drain() {
        let fd = WAKE_READ.load(Ordering::SeqCst);
        let mut sink = [0u8; 64];
        // SAFETY: `fd` is the pipe's non-blocking read end and `sink` is a writable buffer of its length.
        while fd >= 0 && unsafe { libc::read(fd, sink.as_mut_ptr().cast(), sink.len()) } > 0 {}
    }

    pub(super) fn wake() {
        let fd = WAKE_WRITE.load(Ordering::SeqCst);
        if fd >= 0 {
            // SAFETY: writing one byte from a live buffer; a full pipe already holds a wake, so the result is ignored.
            unsafe {
                libc::write(fd, [1u8].as_ptr().cast(), 1);
            }
        }
    }

    fn open_wake_pipe() -> io::Result<()> {
        if WAKE_READ.load(Ordering::SeqCst) >= 0 {
            return Ok(());
        }
        let mut ends = [0 as libc::c_int; 2];
        // SAFETY: `ends` holds the two descriptors `pipe` fills in.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in ends {
            // SAFETY: `fd` was just opened and is owned here.
            let set = unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0
                    && libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) == 0
            };
            if !set {
                return Err(io::Error::last_os_error());
            }
        }
        WAKE_WRITE.store(ends[1], Ordering::SeqCst);
        WAKE_READ.store(ends[0], Ordering::SeqCst);
        Ok(())
    }

    extern "C" fn handle(signal: libc::c_int) {
        deliver(if signal == libc::SIGINT {
            HostSignal::Interrupt
        } else {
            HostSignal::Terminate
        });
    }

    pub(super) fn exit_now(code: u8) -> ! {
        // SAFETY: `_exit` is async-signal-safe and takes no pointers.
        unsafe { libc::_exit(i32::from(code)) }
    }

    pub(super) fn install() -> io::Result<()> {
        open_wake_pipe()?;
        // SAFETY: the action is fully initialised before use, and `handle` only writes to an atomic and a pipe.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handle as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&raw mut action.sa_mask);
            for signal in [libc::SIGINT, libc::SIGTERM] {
                if libc::sigaction(signal, &raw const action, std::ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if libc::signal(libc::SIGPIPE, libc::SIG_IGN) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod os {
    use std::io;

    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows_sys::Win32::Foundation::{FALSE, TRUE};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::IO::PostQueuedCompletionStatus;

    use super::{HostSignal, deliver};
    use crate::runtime::host::windows::WAKE_KEY;

    static WAKE_PORT: AtomicIsize = AtomicIsize::new(0);

    /// The completion port a blocked wait dequeues from; a delivered signal posts a packet to it.
    pub(crate) fn set_wake_port(port: isize) {
        WAKE_PORT.store(port, Ordering::SeqCst);
    }

    pub(crate) fn clear_wake_port(port: isize) {
        let _ = WAKE_PORT.compare_exchange(port, 0, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub(super) fn wake() {
        let port = WAKE_PORT.load(Ordering::SeqCst);
        if port != 0 {
            // SAFETY: the port is registered only while its owner is alive, and a packet carries no pointer.
            unsafe {
                PostQueuedCompletionStatus(
                    port as *mut std::ffi::c_void,
                    0,
                    WAKE_KEY,
                    std::ptr::null(),
                );
            }
        }
    }

    unsafe extern "system" fn handle(event: u32) -> i32 {
        match event {
            CTRL_C_EVENT => deliver(HostSignal::Interrupt),
            CTRL_BREAK_EVENT => deliver(HostSignal::Terminate),
            _ => return FALSE,
        }
        TRUE
    }

    pub(super) fn exit_now(code: u8) -> ! {
        std::process::exit(i32::from(code))
    }

    pub(super) fn install() -> io::Result<()> {
        // SAFETY: `handle` is a valid handler routine for the life of the process and only touches an atomic.
        if unsafe { SetConsoleCtrlHandler(Some(handle), TRUE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(target_family = "wasm")]
mod os {
    use std::io;

    pub(super) fn wake() {}

    pub(super) fn exit_now(code: u8) -> ! {
        std::process::exit(i32::from(code))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature the other platforms share"
    )]
    pub(super) fn install() -> io::Result<()> {
        Ok(())
    }
}
