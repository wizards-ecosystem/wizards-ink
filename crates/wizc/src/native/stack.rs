//! The running thread's stack bounds, which the direct-call stack floor stays
//! above. It serves compiled native code and asks the platform through calls
//! Miri cannot make, so it sits outside the Miri scope's coverage gate.

use std::cell::OnceCell;

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), allow(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static BOUNDS: OnceCell<Option<(usize, usize)>> = const { OnceCell::new() };
}

/// The lowest address the stack holding `here` may use, or `None` where the
/// platform does not say or `here` lies outside the thread's stack, as on a
/// fiber or a coroutine's own stack.
pub(super) fn stack_low_below(here: usize) -> Option<usize> {
    let (low, high) = BOUNDS.with(|bounds| *bounds.get_or_init(query))?;
    (low < here && here <= high).then_some(low)
}

/// The thread's stack as `(low, high)`: Windows reports the reservation, whose
/// lowest pages are the guard page, the last page and the stack guarantee.
#[cfg(windows)]
fn query() -> Option<(usize, usize)> {
    let (mut low, mut high) = (0_usize, 0_usize);
    // SAFETY: both pointers name live, writable locals, which the call fills
    // with the current thread's stack limits; it has no other effect.
    unsafe {
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
    }
    (low != 0 && low < high).then_some((low, high))
}

/// The thread's stack as `(low, high)`, above the guard glibc reports. On the
/// main thread glibc derives the region from `RLIMIT_STACK` at query time.
#[cfg(target_os = "linux")]
fn query() -> Option<(usize, usize)> {
    let mut attr = std::mem::MaybeUninit::<libc::pthread_attr_t>::uninit();
    // SAFETY: `pthread_getattr_np` initializes the attribute object behind the
    // pointer when it returns 0; only then is it read, always through that
    // pointer, and it is destroyed once.
    unsafe {
        let attr = attr.as_mut_ptr();
        if libc::pthread_getattr_np(libc::pthread_self(), attr) != 0 {
            return None;
        }
        let mut base = std::ptr::null_mut();
        let mut size = 0;
        let mut guard = 0;
        let stack = libc::pthread_attr_getstack(attr, &mut base, &mut size);
        let guarded = libc::pthread_attr_getguardsize(attr, &mut guard);
        libc::pthread_attr_destroy(attr);
        let low = base as usize;
        (stack == 0 && guarded == 0 && low != 0).then(|| (low + guard, low + size))
    }
}

#[cfg(target_os = "macos")]
fn query() -> Option<(usize, usize)> {
    // SAFETY: both calls only read the calling thread's own stack record.
    let (high, size) = unsafe {
        let this = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(this) as usize,
            libc::pthread_get_stacksize_np(this),
        )
    };
    high.checked_sub(size).map(|low| (low, high))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn query() -> Option<(usize, usize)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The query is platform code this repository runs on Windows and Linux;
    /// the macOS arm compiles there but is not exercised here.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot call pthread_getattr_np")]
    fn a_thread_stack_low_bound_lies_below_its_live_frames_at_least_its_size_away() {
        const SIZE: usize = 256 * 1024;
        std::thread::Builder::new()
            .stack_size(SIZE)
            .spawn(|| {
                let here = 0_u8;
                let here = std::hint::black_box(&raw const here) as usize;
                let low = stack_low_below(here).expect("the platform reports stack bounds");
                assert!(low < here, "{low:#x} below {here:#x}");
                // Only a lower limit holds: glibc may hand a thread a cached
                // stack larger than it asked for, and reports that mapping.
                // The thread's own record and TLS sit above this frame.
                assert!(
                    here - low >= SIZE - 64 * 1024,
                    "a {SIZE}-byte thread's frame lies only {} bytes above its low bound",
                    here - low
                );
                assert_eq!(stack_low_below(here), Some(low));
            })
            .expect("a thread")
            .join()
            .expect("the query stays on the thread's stack");
    }

    /// A stack pointer outside the thread's own stack, as on a fiber, has no
    /// known bound, so no direct call is made there.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot call pthread_getattr_np")]
    fn an_address_outside_the_thread_stack_has_no_known_bound() {
        let here = 0_u8;
        let here = std::hint::black_box(&raw const here) as usize;
        let low = stack_low_below(here).expect("the platform reports stack bounds");
        let elsewhere = Box::new([0_u8; 64]);
        assert_eq!(stack_low_below(elsewhere.as_ptr() as usize), None);
        assert_eq!(stack_low_below(low), None);
    }
}
