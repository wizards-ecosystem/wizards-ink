//! Component-enabled process entry for compiled Wizzy executables.

use std::ffi::{c_char, c_int};

/// # Safety
///
/// The object provides live code and immutable descriptors compiled from the same program.
/// `argv` contains `argc` NUL-terminated process arguments.
#[unsafe(export_name = wizexec::compiled_symbol!(wizbin_component_main))]
pub unsafe extern "C" fn wizbin_compiled_component_main(
    argc: c_int,
    argv: *const *const c_char,
    launch: *const wizexec::compiled::abi::Launch,
) -> c_int {
    // SAFETY: the object supplies matching compiled descriptors and launch data.
    unsafe {
        wizbin::compiled::entry(
            argc,
            argv,
            launch,
            Some(wizexec::compiled::foreign::Support::of::<
                wizcomp::compiled::Runtime,
            >()),
        )
    }
}
