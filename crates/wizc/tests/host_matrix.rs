//! The host-semantics matrix: every fixture in `fixtures/host` runs under the production and the simulation driver, and the class its header gives for this target decides what the two runs must show.
//! `harness = false`: with the environment variable set, `main` plays the child, so the output is only what the child prints.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use wizc::authority::CheckedLaunch;

use wizc::project::{self, ModuleData};
use wizc::{interp, vm};
use wizexec::authority::Launch;
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::files::HostPath;
use wizexec::runtime::host::{HostOp, HostSignal, signals};
use wizexec::runtime::{
    ProductionDriver, RuntimeDriver, ScheduleStrategy, ScriptedFault, SimulationDriver,
};
use wizhost::fault_matrix::SimulationWorld;

mod support;

use support::scratch;

const MODE: &str = "WZ_CHILD";
const SIMULATED_EXE: &str = "wz-child";
const WAITING: &str = "waiting\n";

fn child(mode: &str) {
    match mode {
        "stall" => {
            println!("ready");
            std::io::stdout().flush().unwrap();
            std::thread::sleep(Duration::from_mins(10));
        }
        "exit" => std::process::exit(std::env::var("WZ_CODE").unwrap().parse().unwrap()),
        "env-names" => {
            let (modules, checked) = checked(ENV_NAMES);
            let units = units(&modules);
            let launch = Launch::unflagged(&checked, &units).unwrap();
            let mut stdout = std::io::stdout();
            let mut stderr = std::io::stderr();
            let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
            let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
            if let Some(failure) = &outcome.failure {
                eprint!("{failure}");
            }
            std::process::exit(i32::from(outcome.code));
        }
        "interrupt-twice" => {
            signals::install().unwrap();
            signals::deliver(HostSignal::Interrupt);
            signals::deliver(HostSignal::Interrupt);
            std::thread::sleep(Duration::from_secs(30));
            std::process::exit(1);
        }
        other => panic!("unknown child mode {other}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cell {
    Defined,
    HostReported,
    Unsupported,
}

fn cell(text: &str) -> Cell {
    match text {
        "defined" => Cell::Defined,
        "host-reported" => Cell::HostReported,
        "unsupported" => Cell::Unsupported,
        _ => panic!("`{text}` is not a cell class"),
    }
}

/// What one fixture says of itself in its `//` header: its class on this target, the world its simulation starts from, and what both runs must show.
struct Fixture {
    name: String,
    source: String,
    class: Cell,
    world: String,
    signal: Option<HostSignal>,
    exit: u8,
    fails: Option<String>,
    fault: Option<(String, u64, String)>,
    reported: Option<String>,
    simulated: Option<String>,
    unnamed_entry: bool,
}

fn fixtures() -> Vec<Fixture> {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/host");
    let mut fixtures: Vec<Fixture> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_string();
            fixture(name, std::fs::read_to_string(&path).unwrap())
        })
        .collect();
    fixtures.sort_by(|left, right| left.name.cmp(&right.name));
    fixtures
}

fn fixture(name: String, source: String) -> Fixture {
    let target = std::env::consts::OS;
    let mut class = None;
    let mut world = None;
    let mut fixture = Fixture {
        name,
        source: String::new(),
        class: Cell::Defined,
        world: String::new(),
        signal: None,
        exit: 0,
        fails: None,
        fault: None,
        reported: None,
        simulated: None,
        unnamed_entry: false,
    };
    for line in source.lines() {
        let Some(comment) = line.strip_prefix("// ") else {
            break;
        };
        let (key, value) = comment
            .split_once(": ")
            .unwrap_or_else(|| panic!("{}: `{line}` is not `// key: value`", fixture.name));
        match key.split_once(' ') {
            None if ["linux", "windows", "macos"].contains(&key) => {
                if key == target {
                    class = Some(cell(value));
                }
            }
            None if key == "world" => world = Some(value.to_string()),
            None if key == "signal" => {
                fixture.signal = Some(serde_json::from_value(value.into()).unwrap());
            }
            None if key == "exit" => fixture.exit = value.parse().unwrap(),
            None if key == "fails" => fixture.fails = Some(value.to_string()),
            None if key == "entry" && value == "not-utf8" => fixture.unnamed_entry = true,
            None if key == "fault" => {
                let mut parts = value.splitn(3, ' ');
                let (Some(operation), Some(occurrence), Some(message)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    panic!(
                        "{}: `// fault: <operation> <occurrence> <message>`",
                        fixture.name
                    );
                };
                fixture.fault = Some((
                    operation.to_string(),
                    occurrence.parse().unwrap(),
                    message.to_string(),
                ));
            }
            Some(("reported", "simulation")) => fixture.simulated = Some(value.to_string()),
            Some(("reported", host)) => {
                if host == target {
                    fixture.reported = Some(value.to_string());
                }
            }
            _ => panic!("{}: unknown header `{line}`", fixture.name),
        }
    }
    fixture.class = class.unwrap_or_else(|| panic!("{} names no class for {target}", fixture.name));
    fixture.world = world.unwrap_or_else(|| panic!("{} names no world", fixture.name));
    fixture.source = source;
    fixture
}

fn slash(path: impl AsRef<Path>) -> String {
    path.as_ref().to_str().unwrap().replace('\\', "/")
}

fn units(modules: &[ModuleData]) -> Vec<interp::ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(
            tables.diagnostics.is_empty(),
            "{:?}\n{source}",
            tables.diagnostics
        );
    }
    (modules, checked)
}

#[derive(Debug)]
struct Run {
    stdout: String,
    code: u8,
    failure: Option<String>,
    closes: usize,
}

fn closes(trace: &[wizexec::runtime::EffectEvent]) -> usize {
    trace
        .iter()
        .filter(|event| event.operation.as_str().starts_with("fs.close:#"))
        .count()
}

/// What the program wrote, and a wake for whoever waits on what it has written so far.
#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    hold_at_waiting: bool,
}

#[derive(Clone, Default)]
struct Shared(Arc<(Mutex<Output>, Condvar)>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let (output, wake) = &*self.0;
        let mut output = output.lock().unwrap();
        output.bytes.extend_from_slice(bytes);
        wake.notify_all();
        while output.hold_at_waiting && output.bytes.ends_with(WAITING.as_bytes()) {
            output = wake.wait(output).unwrap();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.0.lock().unwrap().bytes.clone()).unwrap()
    }

    fn hold_at_waiting(&self) {
        self.0.0.lock().unwrap().hold_at_waiting = true;
    }

    fn release(&self) {
        let (output, wake) = &*self.0;
        output.lock().unwrap().hold_at_waiting = false;
        wake.notify_all();
    }

    fn await_end(&self, end: &str) {
        let (output, wake) = &*self.0;
        let timed_out = wake
            .wait_timeout_while(output.lock().unwrap(), Duration::from_mins(1), |output| {
                !output.bytes.ends_with(end.as_bytes())
            })
            .unwrap()
            .1
            .timed_out();
        assert!(!timed_out, "the program never wrote `{end}`");
    }
}

// `raise` runs the handler before it returns, so the signal has arrived when `send` does.
fn send(signal: HostSignal) {
    #[cfg(unix)]
    {
        let number = match signal {
            HostSignal::Interrupt => libc::SIGINT,
            HostSignal::Terminate => libc::SIGTERM,
        };
        // SAFETY: raising a signal at this thread has no memory effects; the installed handler only sets a flag.
        unsafe {
            libc::raise(number);
        }
    }
    #[cfg(windows)]
    signals::deliver(signal);
}

fn produce(source: &str, signal: Option<HostSignal>) -> Run {
    let out = Shared::default();
    if signal.is_some() {
        out.hold_at_waiting();
    }
    let sink = out.clone();
    let source = source.to_owned();
    let running = std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = Launch::unflagged(&checked, &units).unwrap();
        let mut stdout = sink;
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr).traced();
        let outcome = vm::run_main_with_profile(
            &checked,
            &units,
            &launch,
            &mut driver,
            ExecutionProfile::default(),
        );
        (outcome.code, outcome.failure, closes(driver.effect_trace()))
    });
    if let Some(signal) = signal {
        out.await_end(WAITING);
        send(signal);
        out.release();
    }
    let (code, failure, closes) = running.join().unwrap();
    Run {
        stdout: out.text(),
        code,
        failure,
        closes,
    }
}

fn simulate(fixture: &Fixture, source: &str) -> Run {
    let world = SimulationWorld::from_json(&fixture.world).unwrap();
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let mut driver: SimulationDriver = world.driver(3, ExecutionProfile::default());
    driver.strategy = ScheduleStrategy::Fifo;
    // A world holds names as text, so a host that cannot name an entry is simulated by the answer that host gives.
    if fixture.class == Cell::Unsupported {
        let (operation, occurrence, message) = fixture
            .fault
            .as_ref()
            .unwrap_or_else(|| panic!("{} is unsupported here and scripts no fault", fixture.name));
        driver.script_fault(ScriptedFault::new(
            operation.as_str(),
            *occurrence,
            std::io::ErrorKind::Unsupported,
            message.as_str(),
        ));
    }
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    Run {
        stdout: driver.stdout_text(),
        code: outcome.code,
        failure: outcome.failure,
        closes: closes(driver.effect_trace()),
    }
}

/// A file in `root` whose name is not valid Unicode, where the host can hold one.
fn place_unnamed_entry(root: &Path) {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::ffi::OsStrExt as _;
        std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"bad-\xff")), "").unwrap();
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        let name = std::ffi::OsString::from_wide(&[0x62, 0xD800]);
        std::fs::write(root.join(name), "").unwrap();
    }
    #[cfg(target_os = "macos")]
    let _ = root;
}

fn host_line(run: &Run) -> Option<&str> {
    run.stdout.lines().find(|line| line.starts_with("host: "))
}

fn without_host_lines(run: &Run) -> Vec<&str> {
    run.stdout
        .lines()
        .filter(|line| !line.starts_with("host: "))
        .collect()
}

fn the_cell_decides_what_the_two_drivers_must_show() {
    for fixture in fixtures() {
        let Fixture { name, class, .. } = &fixture;
        let root = scratch(name);
        if fixture.unnamed_entry {
            place_unnamed_entry(&root);
        }
        let produced = fixture
            .source
            .replace("ROOT", &slash(&root))
            .replace("EXE", &slash(std::env::current_exe().unwrap()))
            .replace("TMP", &slash(std::env::temp_dir()));
        let simulated = fixture
            .source
            .replace("ROOT", "/work")
            .replace("EXE", SIMULATED_EXE)
            .replace("TMP", "/tmp");
        let production = produce(&produced, fixture.signal);
        let simulation = simulate(&fixture, &simulated);
        let context =
            format!("{name} ({class:?})\nproduction: {production:?}\nsimulation: {simulation:?}");
        for run in [&production, &simulation] {
            assert_eq!(run.code, fixture.exit, "{context}");
            match &fixture.fails {
                Some(reason) => assert!(
                    run.failure
                        .as_deref()
                        .is_some_and(|failure| failure.contains(reason.as_str())),
                    "{context}"
                ),
                None => assert!(run.failure.is_none(), "{context}"),
            }
        }
        assert_eq!(production.closes, simulation.closes, "{context}");
        match class {
            Cell::Defined => assert_eq!(production.stdout, simulation.stdout, "{context}"),
            Cell::HostReported => {
                assert_eq!(
                    without_host_lines(&production),
                    without_host_lines(&simulation),
                    "{context}"
                );
                let host = host_line(&production);
                assert!(host.is_some(), "{context}");
                if let Some(expected) = &fixture.reported {
                    assert_eq!(host, Some(expected.as_str()), "{context}");
                }
                assert_eq!(
                    host_line(&simulation),
                    fixture.simulated.as_deref(),
                    "{context}"
                );
            }
            Cell::Unsupported => {
                assert_eq!(production.stdout, simulation.stdout, "{context}");
                assert!(production.stdout.contains("unsupported:"), "{context}");
            }
        }
        if fixture.signal.is_some() {
            assert_eq!(production.closes, 1, "{context}");
            assert!(!signals::pending(), "{context}");
        }
        println!("matrix {} {name} {class:?} ok", std::env::consts::OS);
        let _ = std::fs::remove_dir_all(root);
    }
}

fn the_handlers_route_the_signals_by_name_and_ignore_sigpipe() {
    signals::install().unwrap();
    assert_eq!(signals::take(), None);
    #[cfg(unix)]
    {
        for (signal, expected) in [
            (HostSignal::Interrupt, HostSignal::Interrupt),
            (HostSignal::Terminate, HostSignal::Terminate),
        ] {
            send(signal);
            assert_eq!(signals::take(), Some(expected));
        }
        // SAFETY: reading a disposition into a zeroed out-structure has no other effect.
        let disposition = unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGPIPE, std::ptr::null(), &raw mut old);
            old.sa_sigaction
        };
        assert_eq!(disposition, libc::SIG_IGN);
    }
    signals::deliver(HostSignal::Terminate);
    signals::deliver(HostSignal::Interrupt);
    assert_eq!(signals::take(), Some(HostSignal::Interrupt));
    assert_eq!(signals::take(), Some(HostSignal::Terminate));
    assert_eq!(signals::take(), None);
}

fn a_blocked_wait_wakes_on_a_delivered_signal() {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
    let op = driver.submit(HostOp::Sleep { ms: 600_000 });
    let sender = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(300));
        signals::deliver(HostSignal::Terminate);
    });
    let started = Instant::now();
    assert!(driver.complete(true).is_empty());
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!(driver.signal(), Some(HostSignal::Terminate));
    driver.abandon(op);
    sender.join().unwrap();
}

fn a_second_interrupt_ends_the_process_at_once() {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env(MODE, "interrupt-twice")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(i32::from(signals::INTERRUPT_EXIT)));
}

fn a_path_that_is_not_utf8_is_the_hosts_to_name_or_refuse() {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
    let path = HostPath::from(&b"no-such-\xff"[..]);
    let error = driver.fs_read_bytes(&path).unwrap_err();
    let expected = if cfg!(windows) {
        std::io::ErrorKind::Unsupported
    } else {
        std::io::ErrorKind::NotFound
    };
    assert_eq!(error.kind(), expected);
}

/// Standard output that takes every write and loses it at the flush.
struct Unflushed;

impl Write for Unflushed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("the device is full"))
    }
}

fn a_failed_final_flush_fails_the_run() {
    let (modules, checked) = checked("fn main() uses io {\n    print(\"held\")\n}\n");
    let units = units(&modules);
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let mut stdout = Unflushed;
    let mut stderr = Vec::new();
    let mut driver = ProductionDriver::new(Vec::new(), 1, &mut stdout, &mut stderr);
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    assert_eq!(outcome.code, 1);
    assert_eq!(
        outcome.failure.as_deref(),
        Some("panic: write to standard output failed\n")
    );
    assert_eq!(
        outcome.failure_detail.map(|failed| failed.cause.kind()),
        Some("panic")
    );
}

fn a_world_names_the_streams_that_are_terminals() {
    let refused = SimulationWorld::from_json(r#"{"terminals": ["screen"]}"#).unwrap_err();
    assert!(refused.contains("`screen`"), "{refused}");
    let repeated =
        SimulationWorld::from_json(r#"{"terminals": ["output", "output"]}"#).unwrap_err();
    assert!(
        repeated.contains("duplicate simulated terminal `output`"),
        "{repeated}"
    );
    let source = "import std.io\n\nfn main(caps: Caps) uses io {\n    let console = io.console(caps)\n    for stream in [io.Stream.Input, io.Stream.Output, io.Stream.Error] {\n        print(\"{stream} {io.is_terminal(stream)} {io.is_terminal(console, stream)}\")\n    }\n}\n";
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let world = SimulationWorld::from_json(r#"{"terminals": ["output"]}"#).unwrap();
    let mut driver = world.driver(3, ExecutionProfile::default());
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    assert!(outcome.failure.is_none(), "{:?}", outcome.failure);
    assert_eq!(
        driver.stdout_text(),
        "Input false false\nOutput true true\nError false false\n"
    );
    let answers: Vec<&str> = driver
        .effect_trace()
        .iter()
        .map(|event| event.operation.as_str())
        .filter(|operation| operation.starts_with("io.is_terminal:"))
        .collect();
    assert_eq!(
        answers,
        [
            "io.is_terminal:input=>false",
            "io.is_terminal:input=>false",
            "io.is_terminal:output=>true",
            "io.is_terminal:output=>true",
            "io.is_terminal:error=>false",
            "io.is_terminal:error=>false",
        ]
    );
}

const ENV_NAMES: &str = "import std.env\n\nfn main(caps: Caps) uses env, io {\n    let seen = env.names(env.only(env.vars(caps), [\"WZ_SEEN\", \"WZ_UNSEEN\"]))\n    print(\"{seen}\")\n}\n";

/// A name that is not valid Unicode, where the host can hold one in its environment.
fn unnamed_variable() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        std::ffi::OsStr::from_bytes(b"WZ_BAD_\xff").to_owned()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        std::ffi::OsString::from_wide(&[0x57, 0x5A, 0xD800])
    }
}

fn env_names_leaves_out_a_name_that_is_not_unicode() {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.env_clear();
    // Windows needs its system root to load the libraries any process starts with.
    if let Some(root) = std::env::var_os("SystemRoot") {
        child.env("SystemRoot", root);
    }
    let output = child
        .env(MODE, "env-names")
        .env("WZ_SEEN", "1")
        .env(unnamed_variable(), "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "[\"WZ_SEEN\"]\n");
}

fn main() -> ExitCode {
    if let Ok(mode) = std::env::var(MODE) {
        child(&mode);
        return ExitCode::SUCCESS;
    }
    signals::install().unwrap();
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let tests: Vec<(&str, fn())> = vec![
        (
            "the_handlers_route_the_signals_by_name_and_ignore_sigpipe",
            the_handlers_route_the_signals_by_name_and_ignore_sigpipe,
        ),
        (
            "a_blocked_wait_wakes_on_a_delivered_signal",
            a_blocked_wait_wakes_on_a_delivered_signal,
        ),
        (
            "a_second_interrupt_ends_the_process_at_once",
            a_second_interrupt_ends_the_process_at_once,
        ),
        (
            "a_path_that_is_not_utf8_is_the_hosts_to_name_or_refuse",
            a_path_that_is_not_utf8_is_the_hosts_to_name_or_refuse,
        ),
        (
            "env_names_leaves_out_a_name_that_is_not_unicode",
            env_names_leaves_out_a_name_that_is_not_unicode,
        ),
        (
            "a_failed_final_flush_fails_the_run",
            a_failed_final_flush_fails_the_run,
        ),
        (
            "a_world_names_the_streams_that_are_terminals",
            a_world_names_the_streams_that_are_terminals,
        ),
        (
            "the_cell_decides_what_the_two_drivers_must_show",
            the_cell_decides_what_the_two_drivers_must_show,
        ),
    ];
    let mut failed = false;
    for (name, test) in tests {
        if !filters.is_empty() && !filters.iter().any(|filter| name.contains(filter.as_str())) {
            continue;
        }
        if std::panic::catch_unwind(test).is_ok() {
            println!("test {name} ... ok");
        } else {
            println!("test {name} ... FAILED");
            failed = true;
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
