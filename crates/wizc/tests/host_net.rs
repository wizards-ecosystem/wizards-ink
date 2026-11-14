//! Sockets, listeners and the resolved-address rule ([ADR-0188]): real loopback sockets on the production driver, scripted networks on the simulation driver.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wizc::authority::{Allowance, Launch};
use wizc::check::Checked;
use wizc::execution::ExecutionProfile;
use wizc::project::{self, ModuleData};
use wizc::runtime::{
    EffectEvent, ProductionDriver, RuntimeDriver, ScheduleStrategy, SimulationDriver,
};
use wizc::vm::fault_matrix::SimulationWorld;
use wizc::{interp, vm};

fn units(modules: &[ModuleData]) -> Vec<interp::ModuleUnit<'_>> {
    modules.iter().map(ModuleData::unit).collect()
}

fn checked(source: &str) -> (Vec<ModuleData>, Checked) {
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

fn launch(checked: &Checked, flags: &[String]) -> Launch {
    if flags.is_empty() {
        return Launch::unflagged(checked);
    }
    let allowance = Allowance::parse(checked.world(), flags, false).unwrap();
    Launch::authorize(checked, &allowance).unwrap()
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }

    fn after(&self, prefix: &str) -> String {
        let end = Instant::now() + Duration::from_mins(1);
        loop {
            if let Some(rest) = self
                .text()
                .lines()
                .find_map(|line| line.strip_prefix(prefix).map(str::to_string))
            {
                return rest;
            }
            assert!(Instant::now() < end, "no `{prefix}` in {:?}", self.text());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Run {
    stdout: String,
    failure: Option<String>,
    leaked: usize,
    trace: Vec<EffectEvent>,
}

impl Run {
    fn count(&self, prefix: &str) -> usize {
        self.trace
            .iter()
            .filter(|event| event.operation.as_str().starts_with(prefix))
            .count()
    }
}

struct Running {
    out: Shared,
    handle: JoinHandle<Run>,
}

impl Running {
    fn finish(self) -> Run {
        self.handle.join().unwrap()
    }
}

fn start(source: &str, flags: &[String]) -> Running {
    let (source, flags) = (source.to_owned(), flags.to_vec());
    let out = Shared::default();
    let sink = out.clone();
    let handle = std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = launch(&checked, &flags);
        let (mut stdout, mut stderr) = (sink, Shared::default());
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr);
        let outcome = vm::run_main_with_profile(
            &checked,
            &units,
            &launch,
            &mut driver,
            ExecutionProfile::default(),
        );
        let (leaked, trace) = (
            driver.leaked_process_handles(),
            driver.effect_trace().to_vec(),
        );
        drop(driver);
        Run {
            stdout: stdout.text(),
            failure: outcome.failure,
            leaked,
            trace,
        }
    });
    Running { out, handle }
}

fn host(source: &str, flags: &[String]) -> Run {
    start(source, flags).finish()
}

fn connect(port: &str) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port.trim().parse().unwrap())).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_mins(1)))
        .unwrap();
    stream
}

const ECHO: &str = r#"
import std.net

fn shout(connection: net.Socket) uses io {
    var socket = connection
    var seen = 0
    loop {
        match net.read(&socket, 3) {
            Ok(chunk) => {
                if chunk.len() == 0 {
                    break
                }
                if chunk.len() > 3 {
                    print("oversized")
                }
                seen += chunk.len()
                let _ = net.write(&socket, chunk)
            }
            Err(_) => {
                break
            }
        }
    }
    print("served {seen}")
    close(socket)
}

fn main(caps: Caps) uses io, net.listen {
    let host = net.host(caps, "127.0.0.1").unwrap()
    var listener = net.listen(caps, net.Bind(host: host, port: 0)).unwrap()
    print("port={net.local_port(listener)}")
    scope {
        for _ in 0..2 {
            let socket = net.accept(&listener).unwrap()
            let _ = spawn shout(socket)
        }
    }
    close(listener)
}
"#;

#[test]
fn a_listener_on_port_zero_reports_its_port_and_each_connection_moves_into_a_task() {
    let running = start(ECHO, &[]);
    let port = running.out.after("port=");
    assert_ne!(port.trim(), "0");
    let (mut first, mut second) = (connect(&port), connect(&port));
    first.write_all(b"abcdefgh").unwrap();
    second.write_all(b"ijklmnop").unwrap();
    let (mut echoed, mut other) = ([0; 8], [0; 8]);
    first.read_exact(&mut echoed).unwrap();
    second.read_exact(&mut other).unwrap();
    assert_eq!(&echoed, b"abcdefgh");
    assert_eq!(&other, b"ijklmnop");
    first.shutdown(std::net::Shutdown::Write).unwrap();
    second.shutdown(std::net::Shutdown::Write).unwrap();
    let run = running.finish();
    assert_eq!(run.failure, None);
    assert_eq!(run.stdout.matches("served 8").count(), 2, "{}", run.stdout);
    assert!(!run.stdout.contains("oversized"));
    assert_eq!(run.leaked, 0);
    assert_eq!(
        run.count("net.close:#"),
        3,
        "two sockets and the listener close once each"
    );
}

fn silent_peer() -> (String, JoinHandle<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_mins(1)))
            .unwrap();
        let mut byte = [0; 1];
        stream.read(&mut byte).is_ok_and(|count| count == 0)
    });
    (port, handle)
}

const READER: &str = r#"
import std.net

fn reader(connection: net.Socket) uses io {
    var socket = connection
    let first = net.read(&socket, 16)
    print("unexpected {first.is_ok()}")
    close(socket)
}

fn boom() {
    panic("boom")
}

fn main(caps: Caps) uses io, net.connect {
    let host = net.host(caps, "127.0.0.1").unwrap()
    let socket = net.connect(host, PORT).unwrap()
    scope {
        let _ = spawn reader(socket)
        let _ = spawn boom()
    }
}
"#;

#[test]
fn cancellation_during_a_parked_read_abandons_it_and_closes_the_socket() {
    let (port, peer) = silent_peer();
    let run = host(&READER.replace("PORT", &port), &[]);
    assert!(
        run.failure
            .as_deref()
            .is_some_and(|failure| failure.contains("boom")),
        "{:?}",
        run.failure
    );
    assert!(run.count("host.abandon:#") >= 1, "{:?}", run.trace);
    assert!(!run.stdout.contains("unexpected"));
    assert_eq!(run.leaked, 0);
    assert_eq!(run.count("net.close:#"), 1);
    assert!(peer.join().unwrap(), "the peer saw the connection end");
}

fn simulate(source: &str) -> (SimulationDriver, wizc::interp::RunOutcome) {
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = launch(&checked, &[]);
    let mut driver = SimulationWorld::default().driver(11, ExecutionProfile::default());
    driver.strategy = ScheduleStrategy::Fifo;
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    (driver, outcome)
}

const SERVICE: &str = include_str!("../../../examples/v0.3/http_service.wzi");

#[test]
fn a_service_whose_listener_never_hears_a_connection_ends_in_the_deadlock_verdict() {
    let (driver, outcome) = simulate(SERVICE);
    assert!(
        outcome
            .failure
            .as_deref()
            .is_some_and(|f| f.contains("every task is blocked")),
        "{:?}",
        outcome.failure
    );
    assert!(
        driver.stdout.starts_with("listening on :8080"),
        "{}",
        driver.stdout
    );
    assert_eq!(driver.outstanding_operations(), 0);
}
