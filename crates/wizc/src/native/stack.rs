//! The running thread's stack bounds, which the direct-call stack floor stays
//! above. JIT-only: it serves compiled native code, which Miri cannot run, so
//! it sits outside the Miri scope's coverage gate with the rest of `native`.

use std::cell::OnceCell;

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), allow(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static LOW: OnceCell<Option<usize>> = const { OnceCell::new() };
}

/// The lowest address this thread's stack may use, above any guard region the
/// platform reports, or `None` where the platform does not say.
pub(super) fn thread_stack_low() -> Option<usize> {
    LOW.with(|low| *low.get_or_init(query))
}

#[cfg(windows)]
fn query() -> Option<usize> {
    let (mut low, mut high) = (0_usize, 0_usize);
    // SAFETY: both pointers name live, writable locals, which the call fills
    // with the current thread's stack limits; it has no other effect.
    unsafe {
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
    }
    (low != 0 && low < high).then_some(low)
}

#[cfg(target_os = "linux")]
fn query() -> Option<usize> {
    let mut attr = std::mem::MaybeUninit::<libc::pthread_attr_t>::uninit();
    // SAFETY: `pthread_getattr_np` initializes `attr` for the calling thread
    // when it returns 0; only then is `attr` read, and it is destroyed once.
    unsafe {
        if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
            return None;
        }
        let mut attr = attr.assume_init();
        let mut base = std::ptr::null_mut();
        let mut size = 0;
        let mut guard = 0;
        let stack = libc::pthread_attr_getstack(&attr, &mut base, &mut size);
        let guarded = libc::pthread_attr_getguardsize(&attr, &mut guard);
        libc::pthread_attr_destroy(&mut attr);
        (stack == 0 && guarded == 0 && !base.is_null()).then(|| base as usize + guard)
    }
}

#[cfg(target_os = "macos")]
fn query() -> Option<usize> {
    // SAFETY: both calls only read the calling thread's own stack record.
    let (high, size) = unsafe {
        let this = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(this) as usize,
            libc::pthread_get_stacksize_np(this),
        )
    };
    high.checked_sub(size)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn query() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The query is platform code this repository runs only on Windows and
    /// Linux; the macOS arm compiles there but is not exercised here.
    #[test]
    fn a_thread_stack_low_bound_lies_below_its_live_frames_within_its_size() {
        const SIZE: usize = 256 * 1024;
        std::thread::Builder::new()
            .stack_size(SIZE)
            .spawn(|| {
                let low = thread_stack_low().expect("the platform reports stack bounds");
                let here = 0_u8;
                let here = std::hint::black_box(&raw const here) as usize;
                assert!(low < here, "{low:#x} below {here:#x}");
                assert!(
                    here - low <= SIZE + 64 * 1024,
                    "a {SIZE}-byte thread's frame lies {} bytes above its low bound",
                    here - low
                );
                assert_eq!(thread_stack_low(), Some(low));
            })
            .expect("a thread")
            .join()
            .expect("the query stays on the thread's stack");
    }
}
