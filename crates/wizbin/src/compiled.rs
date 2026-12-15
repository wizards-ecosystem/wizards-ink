use std::ffi::{c_char, c_int};
use std::io::Write;
use std::slice;

use wizexec::compiled::abi::Launch;
use wizexec::compiled::layouts::StaticTable;
use wizexec::compiled::sites::{self, Site};
use wizexec::compiled::start;
use wizexec::execution::ExecutionOptions;

/// # Safety
/// The object writer supplies immutable tables, their exact lengths and a live entry
/// with the same layouts, sites and frame bound for the whole process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizbin_compiled_main(
    _argc: c_int,
    _argv: *const *const c_char,
    layouts: *const StaticTable,
    names: *const u8,
    sites: *const Site,
    launch: *const Launch,
) -> c_int {
    // SAFETY: These two descriptors are aligned static data owned by this executable.
    let (table, launch) = unsafe { ((*layouts).table(), &*launch) };
    let profile = ExecutionOptions {
        max_call_depth: launch.depth_limit,
    }
    .validate()
    .expect("a build validated the launch profile");
    // SAFETY: All code and data came from the same verified program.
    let result = unsafe {
        start::run(
            launch.entry,
            table,
            profile,
            launch.frame,
            launch.constants,
            u64::MAX,
        )
    };
    match result {
        Ok(()) => 0,
        Err(failure) => {
            // SAFETY: The object writer interns UTF-8 and emits contiguous site records
            // with offsets into that string. Both extents come from its launch descriptor.
            let (sites, names) = unsafe {
                (
                    slice::from_raw_parts(sites, launch.site_count),
                    std::str::from_utf8_unchecked(slice::from_raw_parts(names, launch.name_bytes)),
                )
            };
            let message = sites::render(&failure, sites, names);
            let _ = std::io::stderr().lock().write_all(message.as_bytes());
            1
        }
    }
}
