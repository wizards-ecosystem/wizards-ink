use std::io;
use std::sync::atomic::{AtomicU8, Ordering};

use super::HostSignal;

const INTERRUPT: u8 = 1;
const TERMINATE: u8 = 2;
pub const INTERRUPT_EXIT: u8 = 130;

static PENDING: AtomicU8 = AtomicU8::new(0);

/// Records a signal for the next `take`; a second interrupt before that ends the process at once.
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
mod os {
    use std::io;

    use super::{HostSignal, deliver};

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
        // SAFETY: the action is fully initialised before use, and `handle` only touches an atomic.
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

    use windows_sys::Win32::Foundation::{FALSE, TRUE};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };

    use super::{HostSignal, deliver};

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

    pub(super) fn exit_now(code: u8) -> ! {
        std::process::exit(i32::from(code))
    }

    pub(super) fn install() -> io::Result<()> {
        Ok(())
    }
}
