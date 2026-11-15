//! The host-semantics matrix (docs/design/host-semantics.md): every fixture in `fixtures/host` runs under the production and the simulation driver, and the cell the table gives for this target decides what the two runs must show.
//! `harness = false`: with the environment variable set, `main` plays the child, so the output is only what the child prints.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wizc::authority::Launch;
use wizc::execution::ExecutionProfile;
use wizc::project::{self, ModuleData};
use wizc::runtime::files::HostPath;
use wizc::runtime::host::{HostOp, HostSignal, signals};
use wizc::runtime::{
    ProductionDriver, RuntimeDriver, ScheduleStrategy, ScriptedFault, SimulationDriver,
};
use wizc::vm::fault_matrix::SimulationWorld;
use wizc::{interp, vm};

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
    match text.split_whitespace().next() {
        Some("defined") => Cell::Defined,
        Some("host-reported") => Cell::HostReported,
        Some("unsupported") => Cell::Unsupported,
        _ => panic!("`{text}` is not a cell class"),
    }
}

fn target_column() -> usize {
    if cfg!(target_os = "linux") {
        0
    } else if cfg!(windows) {
        1
    } else if cfg!(target_os = "macos") {
        2
    } else {
        panic!("the matrix has no column for this target")
    }
}

fn rows() -> Vec<(String, Cell)> {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/design/host-semantics.md"
    ))
    .unwrap();
    text.lines()
        .skip_while(|line| !line.starts_with("| Behavior |"))
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| {
            let columns: Vec<&str> = line.split('|').map(str::trim).collect();
            let fixture = columns.get(2)?.strip_prefix('`')?.strip_suffix('`')?;
            Some((fixture.to_string(), cell(columns.get(3 + target_column())?)))
        })
        .collect()
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/host/{name}.wzi",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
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

fn closes(trace: &[wizc::runtime::EffectEvent]) -> usize {
    trace
        .iter()
        .filter(|event| event.operation.as_str().starts_with("fs.close:#"))
        .count()
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn send(signal: HostSignal) {
    #[cfg(unix)]
    {
        let number = match signal {
            HostSignal::Interrupt => libc::SIGINT,
            HostSignal::Terminate => libc::SIGTERM,
        };
        // SAFETY: raising a signal at this process has no memory effects; the installed handler only sets a flag.
        unsafe {
            libc::kill(libc::getpid(), number);
        }
    }
    #[cfg(windows)]
    signals::deliver(signal);
}

fn produce(source: &str, signal: Option<HostSignal>) -> Run {
    let out = Shared::default();
    let sink = out.clone();
    let source = source.to_owned();
    let running = std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = Launch::unflagged(&checked);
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
        let end = Instant::now() + Duration::from_mins(1);
        while !out.text().ends_with(WAITING) {
            assert!(Instant::now() < end, "the program never reached its wait");
            std::thread::sleep(Duration::from_millis(5));
        }
        send(signal);
    }
    let (code, failure, closes) = running.join().unwrap();
    Run {
        stdout: out.text(),
        code,
        failure,
        closes,
    }
}

fn world(name: &str) -> &'static str {
    match name {
        "clock_wall" => r#"{"nowMs":1700000000000}"#,
        "child_exit" => r#"{"processes":[{"exe":"wz-child","code":3}]}"#,
        "child_terminated" => r#"{"processes":[{"exe":"wz-child","stdout":["ready\n"]}]}"#,
        "clock_monotonic" => "{}",
        "signal_interrupt" => {
            r#"{"directories":["/work"],"roots":["/work"],"signals":[[100,"interrupt"]]}"#
        }
        "signal_terminate" => {
            r#"{"directories":["/work"],"roots":["/work"],"signals":[[100,"terminate"]]}"#
        }
        _ => r#"{"directories":["/work"],"roots":["/work"]}"#,
    }
}

fn signal_of(name: &str) -> Option<HostSignal> {
    match name {
        "signal_interrupt" => Some(HostSignal::Interrupt),
        "signal_terminate" => Some(HostSignal::Terminate),
        _ => None,
    }
}

fn simulate(name: &str, class: Cell, source: &str) -> Run {
    let world = SimulationWorld::from_json(world(name)).unwrap();
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);
    let mut driver: SimulationDriver = world.driver(3, ExecutionProfile::default());
    driver.strategy = ScheduleStrategy::Fifo;
    if class == Cell::Unsupported {
        driver.script_fault(ScriptedFault::new(
            "fs.list_dir",
            1,
            std::io::ErrorKind::Unsupported,
            "an entry is not valid UTF-8",
        ));
    }
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    Run {
        stdout: driver.stdout.clone(),
        code: outcome.code,
        failure: outcome.failure,
        closes: closes(driver.effect_trace()),
    }
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizc-host-matrix-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn prepare(name: &str, root: &Path) {
    if name != "dir_entry_not_utf8" {
        return;
    }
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

fn reported(name: &str, production: &str, simulation: &str) -> bool {
    match name {
        "clock_wall" => {
            let value = |line: &str| line.strip_prefix("host: ").unwrap().parse::<i64>().unwrap();
            value(production) > 1_600_000_000_000 && value(simulation) == 1_700_000_000_000
        }
        "dir_case" => {
            let entries = if cfg!(target_os = "linux") { 2 } else { 1 };
            production == format!("host: {entries}") && simulation == "host: 2"
        }
        "child_terminated" => {
            let ended = if cfg!(windows) {
                "host: Exited(1)"
            } else {
                "host: Signaled(15)"
            };
            production == ended && simulation == "host: Signaled(15)"
        }
        other => panic!("no host-reported check for {other}"),
    }
}

fn the_cell_decides_what_the_two_drivers_must_show() {
    for (name, class) in rows() {
        let root = scratch(&name);
        prepare(&name, &root);
        let source = fixture(&name);
        let produced = source
            .replace("ROOT", &slash(&root))
            .replace("EXE", &slash(std::env::current_exe().unwrap()))
            .replace("TMP", &slash(std::env::temp_dir()));
        let simulated = source
            .replace("ROOT", "/work")
            .replace("EXE", SIMULATED_EXE)
            .replace("TMP", "/tmp");
        let production = produce(&produced, signal_of(&name));
        let simulation = simulate(&name, class, &simulated);
        let context =
            format!("{name} ({class:?})\nproduction: {production:?}\nsimulation: {simulation:?}");
        let (code, cancelled) = match name.as_str() {
            "signal_interrupt" => (130, false),
            "signal_terminate" => (1, true),
            _ => (0, false),
        };
        for run in [&production, &simulation] {
            assert_eq!(run.code, code, "{context}");
            assert_eq!(
                run.failure
                    .as_deref()
                    .is_some_and(|f| f.contains("cancelled")),
                cancelled,
                "{context}"
            );
            assert!(cancelled || run.failure.is_none(), "{context}");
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
                let (host, simulated) = (host_line(&production), host_line(&simulation));
                assert!(
                    matches!((host, simulated), (Some(p), Some(s)) if reported(&name, p, s)),
                    "{context}"
                );
            }
            Cell::Unsupported => {
                assert_eq!(production.stdout, simulation.stdout, "{context}");
                assert!(production.stdout.contains("unsupported:"), "{context}");
            }
        }
        if signal_of(&name).is_some() {
            assert_eq!(production.closes, 1, "{context}");
            assert!(!signals::pending(), "{context}");
        }
        println!("matrix {} {name} {class:?} ok", std::env::consts::OS);
        let _ = std::fs::remove_dir_all(root);
    }
}

fn every_fixture_has_a_row_and_every_row_a_fixture() {
    let rows: BTreeSet<String> = rows().into_iter().map(|(name, _)| name).collect();
    let files: BTreeSet<String> =
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/host"))
            .unwrap()
            .map(|entry| {
                let name = entry.unwrap().file_name().into_string().unwrap();
                name.strip_suffix(".wzi").unwrap().to_string()
            })
            .collect();
    assert_eq!(rows, files);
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
            let end = Instant::now() + Duration::from_secs(10);
            while !signals::pending() {
                assert!(Instant::now() < end, "the handler never ran");
                std::thread::sleep(Duration::from_millis(5));
            }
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
            "every_fixture_has_a_row_and_every_row_a_fixture",
            every_fixture_has_a_row_and_every_row_a_fixture,
        ),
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
