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
