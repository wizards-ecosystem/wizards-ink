use std::ffi::{c_char, c_int};
use std::io::Write;
use std::slice;

use wizexec::authority::record::{ForeignPolicy, LaunchRecord};
use wizexec::compiled::abi::Launch;
use wizexec::compiled::foreign::Support;
use wizexec::compiled::layouts::StaticTable;
use wizexec::compiled::sites::{self, Site};
use wizexec::compiled::start;
use wizexec::runtime::{ProductionDriver, fresh_seed, host::signals};

/// # Safety
/// The caller forwards the process arguments. The object writer supplies immutable
/// tables, their exact lengths and a live entry with matching layouts, sites and frame bound.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wizbin_compiled_main(
    argc: c_int,
    argv: *const *const c_char,
    layouts: *const StaticTable,
    names: *const u8,
    sites: *const Site,
    launch: *const Launch,
) -> c_int {
    // SAFETY: The object provides the compiled code and matching immutable descriptors.
    unsafe { entry(argc, argv, layouts, names, sites, launch, None) }
}

/// # Safety
/// The object provides live code and immutable descriptors compiled from the same program.
/// `argv` contains `argc` NUL-terminated process arguments.
pub unsafe fn entry(
    argc: c_int,
    argv: *const *const c_char,
    layouts: *const StaticTable,
    _names: *const u8,
    sites: *const Site,
    launch: *const Launch,
    components: Option<Support>,
) -> c_int {
    let mut stderr = std::io::stderr();
    // SAFETY: The object passes main's process arguments unchanged.
    let args = match unsafe { super::arguments(argc, argv) } {
        Ok(args) => args,
        Err(error) => return super::refused(&mut stderr, error),
    };
    if let Err(error) = signals::install() {
        return super::refused(
            &mut stderr,
            &format!("signal handlers: {}", wizexec::io::io_reason(&error)),
        );
    }
    let mut stdout = std::io::stdout();
    // SAFETY: These two descriptors are aligned static data owned by this executable.
    let (mut table, header) = unsafe { ((*layouts).table(), &*launch) };
    // SAFETY: The object writer supplies one initialized Site per launch site.
    table.sites = unsafe { slice::from_raw_parts(sites, header.site_count) };
    // SAFETY: The serialized launch record immediately follows its fixed descriptor.
    let record = unsafe { slice::from_raw_parts(launch.add(1).cast::<u8>(), header.record_bytes) };
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            return super::refused(&mut stderr, &format!("cannot locate executable: {error}"));
        }
    };
    let Some(root) = executable.parent() else {
        return super::refused(&mut stderr, "cannot locate executable directory");
    };
    let (record, declarations) = match LaunchRecord::decode_executable(record, root) {
        Ok(decoded) => decoded,
        Err(error) => return super::refused(&mut stderr, &error.to_string()),
    };
    if components.is_none() && !declarations.components.is_empty() {
        return super::refused(
            &mut stderr,
            "the selected runtime does not support components",
        );
    }
    let policy = if cfg!(target_env = "musl") {
        ForeignPolicy::ComponentsOnly
    } else {
        ForeignPolicy::BindingsAndComponents
    };
    if policy == ForeignPolicy::ComponentsOnly
        && declarations
            .bindings
            .iter()
            .any(|site| record.launch.opens(site.module.0, site.item))
    {
        return super::refused(
            &mut stderr,
            "the selected runtime cannot open a native binding",
        );
    }
    // SAFETY: All code and data came from the same verified program.
    let result = unsafe {
        let mut driver = ProductionDriver::new(args, fresh_seed(), &mut stdout, &mut stderr);
        start::run(
            start::Image {
                entry: header.entry,
                table,
                frame: header.frame,
                constants: header.constants,
                launch: &record.launch,
                declarations: &declarations,
                components,
            },
            record.profile,
            u64::MAX,
            &mut driver,
        )
    };
    match result {
        Err(error) => super::refused(&mut stderr, &error.to_string()),
        Ok(Ok(())) => 0,
        Ok(Err(failure)) => {
            let message = sites::render(&failure, table.sites, table.names);
            if !message.is_empty() {
                let _ = stderr.lock().write_all(message.as_bytes());
            }
            c_int::from(failure.exit_code())
        }
    }
}
