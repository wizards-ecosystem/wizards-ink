use std::ffi::{c_char, c_int};
use std::io::{Stderr, Write};
use std::slice;

use wizexec::authority::record::{ExecutableDriver, ForeignPolicy, LaunchRecord};
use wizexec::compiled::abi::Launch;
use wizexec::compiled::foreign::Support;
use wizexec::compiled::sites;
use wizexec::compiled::start;
use wizexec::runtime::{ProductionDriver, Sink, fresh_seed, host::signals};
use wizrt::closed::Guest;

/// # Safety
/// The caller forwards the process arguments. The object writer supplies immutable
/// tables, their exact lengths and a live entry with matching layouts, sites and frame bound.
#[unsafe(export_name = wizexec::compiled_symbol!(wizbin_core_main))]
pub unsafe extern "C" fn wizbin_compiled_main(
    argc: c_int,
    argv: *const *const c_char,
    launch: *const Launch,
) -> c_int {
    // SAFETY: The object provides the compiled code and matching immutable descriptors.
    unsafe { entry(argc, argv, launch, None) }
}

/// # Safety
/// The object provides live code and immutable descriptors compiled from the same program.
/// `argv` contains `argc` NUL-terminated process arguments.
pub unsafe fn entry(
    argc: c_int,
    argv: *const *const c_char,
    launch: *const Launch,
    components: Option<Support>,
) -> c_int {
    let mut stderr = Guest::new(std::io::stderr());
    // SAFETY: The object passes main's process arguments unchanged.
    let args = match unsafe { arguments(argc, argv) } {
        Ok(args) => args,
        Err(error) => return refused(&mut stderr, error),
    };
    let mut stdout = Guest::new(std::io::stdout());
    // SAFETY: The launch descriptor and its table are immutable data from this object.
    let (header, table) = unsafe {
        let header = &*launch;
        (header, (*header.table).table())
    };
    // SAFETY: The serialized launch record immediately follows its fixed descriptor.
    let record = unsafe { slice::from_raw_parts(launch.add(1).cast::<u8>(), header.record_bytes) };
    let policy = if cfg!(target_env = "musl") {
        ForeignPolicy::ComponentsOnly
    } else {
        ForeignPolicy::BindingsAndComponents
    };
    let decoded = LaunchRecord::decode_executable_with_driver(record, policy, || {
        std::env::current_exe()
            .ok()?
            .parent()
            .map(std::path::Path::to_owned)
    });
    let (record, declarations, driver) = match decoded {
        Ok(decoded) => decoded,
        Err(error) => return refused(&mut stderr, &error.to_string()),
    };
    if components.is_none() && !declarations.components.is_empty() {
        return refused(
            &mut stderr,
            "the selected runtime does not support components",
        );
    }
    let image = start::Image {
        entry: header.entry,
        table,
        frame: header.frame,
        constants: header.constants,
        launch: &record.launch,
        declarations: &declarations,
        components,
    };
    let result = match driver {
        ExecutableDriver::Production => {
            if let Err(error) = signals::install() {
                return refused(
                    &mut stderr,
                    &format!("signal handlers: {}", wizexec::io::io_reason(&error)),
                );
            }
            let mut driver = ProductionDriver::on(
                args,
                fresh_seed(),
                Sink::attached(&mut stdout, &std::io::stdout()),
                Sink::attached(&mut stderr, &std::io::stderr()),
            );
            // SAFETY: All code and data came from the same verified program.
            unsafe { start::run(image, record.profile, &mut driver) }
        }
        ExecutableDriver::Simulation { world, .. } => {
            let mut driver = world.driver(args);
            // SAFETY: All code and data came from the same verified program.
            let result = unsafe { start::run(image, record.profile, &mut driver) };
            if stdout.write_all(&driver.stdout).is_err()
                || stdout.flush().is_err()
                || stderr.write_all(driver.stderr.as_bytes()).is_err()
            {
                return c_int::from(stdout.closed().or(stderr.closed()).unwrap_or(1));
            }
            result
        }
    };
    let ended = match result {
        Ok(ended) => ended,
        Err(error) => return refused(&mut stderr, &error.to_string()),
    };
    if let Some(closed) = stdout.closed().or(stderr.closed()) {
        return c_int::from(closed);
    }
    let Err(failure) = ended else {
        return 0;
    };
    let message = sites::render(&failure, table.sites, table.names);
    let _ = stderr.write_all(message.as_bytes());
    c_int::from(stderr.closed().unwrap_or(failure.exit_code()))
}

/// The program's arguments, including the invoked executable as its first argument.
#[cfg(unix)]
unsafe fn arguments(argc: c_int, argv: *const *const c_char) -> Result<Vec<String>, &'static str> {
    let count = usize::try_from(argc).map_err(|_| "a negative argument count")?;
    (0..count)
        .map(|index| {
            // SAFETY: `argv` holds `argc` NUL-terminated strings, as the caller guarantees.
            let argument = unsafe { std::ffi::CStr::from_ptr(*argv.add(index)) };
            argument
                .to_str()
                .map(str::to_string)
                .map_err(|_| "an argument is not UTF-8")
        })
        .collect()
}

/// The program's arguments as the host's wide command line holds them.
#[cfg(windows)]
unsafe fn arguments(_: c_int, _: *const *const c_char) -> Result<Vec<String>, &'static str> {
    std::env::args_os()
        .map(|argument| {
            argument
                .into_string()
                .map_err(|_| "an argument is not UTF-8")
        })
        .collect()
}

fn refused(stderr: &mut Guest<Stderr>, error: &str) -> c_int {
    let _ = writeln!(stderr, "error: {error}");
    c_int::from(stderr.closed().unwrap_or(1))
}
