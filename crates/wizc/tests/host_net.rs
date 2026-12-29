//! Sockets, listeners and the resolved-address rule ([ADR-0188]): real loopback sockets on the production driver, scripted networks on the simulation driver.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wizc::authority::CheckedLaunch;

use wizc::check::Checked;
use wizc::project::{self, ModuleData};
use wizc::{interp, vm};
use wizexec::authority::Allowance;
use wizexec::authority::Launch;
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{
    EffectEvent, ProductionDriver, RuntimeDriver, ScheduleStrategy, SimulationDriver,
};
use wizhost::fault_matrix::SimulationWorld;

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

fn launch(checked: &Checked, modules: &[ModuleData], flags: &[String]) -> Launch {
    if flags.is_empty() {
        let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
        return Launch::unflagged(checked, &units).unwrap();
    }
    let allowance = Allowance::parse(flags, false).unwrap();
    Launch::authorize(checked, modules, &allowance)
        .unwrap()
        .unwrap()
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

    // The wait ends when the program does; the long deadline only stops a program that hangs.
    fn after(&self, prefix: &str) -> String {
        let end = Instant::now() + Duration::from_mins(10);
        loop {
            let ended = self.handle.is_finished();
            let text = self.out.text();
            if let Some(rest) = text.lines().find_map(|line| line.strip_prefix(prefix)) {
                return rest.to_string();
            }
            assert!(!ended, "the program ended with no `{prefix}` in {text:?}");
            assert!(Instant::now() < end, "no `{prefix}` in {text:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn start(source: &str, flags: &[String]) -> Running {
    let (source, flags) = (source.to_owned(), flags.to_vec());
    let out = Shared::default();
    let sink = out.clone();
    let handle = std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = launch(&checked, &modules, &flags);
        let (mut stdout, mut stderr) = (sink, Shared::default());
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr).traced();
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
    var listener = net.listen(host, 0).unwrap()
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
    let port = running.after("port=");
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

const REVOKED: &str = r#"
import std.net

fn main(caps: Caps) uses io, net.connect {
    let host = net.host(caps, "127.0.0.1").unwrap()
    let (view, revoker) = revocable(host)
    var socket = net.connect(view, PORT).unwrap()
    close(revoker)
    match net.write(&socket, "x".encode_utf8()) {
        Err(net.Error.Denied(denial)) => print("write {denial.granted}")
        _ => print("write admitted")
    }
    match net.read(&socket, 1) {
        Err(net.Error.Denied(denial)) => print("read {denial.granted}")
        _ => print("read admitted")
    }
    close(socket)
}
"#;

#[test]
fn a_socket_from_a_revoked_host_refuses_every_later_operation() {
    let (port, peer) = silent_peer();
    let run = host(&REVOKED.replace("PORT", &port), &[]);
    assert_eq!(run.failure, None);
    assert_eq!(
        run.stdout,
        "write nothing: it was revoked\nread nothing: it was revoked\n"
    );
    assert_eq!(run.leaked, 0);
    assert!(peer.join().unwrap(), "the peer saw the connection end");
}

fn simulate(source: &str) -> (SimulationDriver, wizexec::interp::RunOutcome) {
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = launch(&checked, &modules, &[]);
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
        driver.stdout_text().starts_with("listening on :8080"),
        "{}",
        driver.stdout_text()
    );
    assert_eq!(driver.outstanding_operations(), 0);
}

#[test]
fn a_large_write_reports_the_accepted_count() {
    let source = r#"
import std.net

fn main(caps: Caps) uses io, net.listen {
    let host = net.host(caps, "127.0.0.1").unwrap()
    var listener = net.listen(host, 0).unwrap()
    print("port={net.local_port(listener)}")
    var socket = net.accept(&listener).unwrap()
    var payload = Bytes()
    for _ in 0..1024 {
        payload.push(65)
    }
    for _ in 0..14 {
        let copy = payload
        payload = payload.concat(copy)
    }
    var at = net.write(&socket, payload).unwrap()
    print("first={at}")
    while at < payload.len() {
        at += net.write(&socket, payload[at..payload.len()]).unwrap()
    }
    close(socket)
    close(listener)
}
"#;
    let running = start(source, &[]);
    let mut peer = connect(&running.after("port="));
    let first: usize = running.after("first=").parse().unwrap();
    assert!(
        (1..=1024 << 14).contains(&first),
        "invalid accepted byte count {first}"
    );
    let mut received = Vec::new();
    peer.read_to_end(&mut received).unwrap();
    assert_eq!(received.len(), 1024 << 14);
    assert!(received.iter().all(|byte| *byte == b'A'));
    let run = running.finish();
    assert_eq!(run.failure, None);
    assert_eq!(run.leaked, 0);
}

const LOCALHOST: &str = r#"
import std.net

fn attempt(label: String, host: net.Host, port: Int) uses io, net.connect {
    match net.connect(host, port) {
        Ok(socket) => {
            print("{label}: connected")
            close(socket)
        }
        Err(net.Error.Denied(denial)) => print("{label}: denied {denial.required}")
        Err(_) => print("{label}: failed")
    }
}

fn main(caps: Caps) uses io, net.connect {
    let literal = net.host(caps, "127.0.0.1").unwrap()
    attempt("literal", literal, PORT)
    attempt("other port", literal, 1)
NAMED}
"#;

#[test]
fn a_name_that_resolves_to_loopback_is_denied_naming_the_address_and_the_literal_is_admitted() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let named = "    let named = net.host(caps, \"localhost\").unwrap()
    attempt(\"name\", named, PORT)
    attempt(\"name other port\", named, 1)
";
    let source = LOCALHOST
        .replace("NAMED", named)
        .replace("PORT", &port.to_string());
    let run = host(&source, &[]);
    assert_eq!(run.failure, None);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines[0], "literal: connected");
    assert_eq!(lines[1], "other port: failed");
    assert!(
        lines[2] == "name: denied 127.0.0.1" || lines[2] == "name: denied ::1",
        "{lines:?}"
    );
    assert!(
        lines[3].starts_with("name other port: denied "),
        "{lines:?}"
    );
    assert_eq!(run.leaked, 0);
    let flags = [
        "io".to_string(),
        format!("net.connect:127.0.0.1:{port}"),
        format!("net.connect:private@localhost:{port}"),
    ];
    let private = host(&source, &flags);
    assert_eq!(private.failure, None);
    assert_eq!(
        private.stdout.lines().collect::<Vec<_>>(),
        [
            "literal: connected",
            "other port: denied port 1",
            "name: connected",
            "name other port: denied port 1"
        ]
    );
    assert_eq!(private.leaked, 0);
    let with_public = host(
        &source,
        &[
            "io".to_string(),
            "net.connect".to_string(),
            flags[2].clone(),
        ],
    );
    assert_eq!(with_public.failure, None);
    let lines: Vec<&str> = with_public.stdout.lines().collect();
    assert_eq!(lines[2], "name: connected");
    assert!(
        lines[3] == "name other port: denied 127.0.0.1"
            || lines[3] == "name other port: denied ::1",
        "{lines:?}"
    );
    assert_eq!(with_public.leaked, 0);
    drop(listener);
}

#[test]
fn a_name_whose_address_embeds_an_internal_one_is_denied_and_a_public_translation_is_admitted() {
    let names = [
        ("translated", "::ffff:0:a00:1", "denied"),
        ("local-nat64", "64:ff9b:1::808:808", "denied"),
        ("public-nat64", "64:ff9b::808:808", "failed"),
    ];
    let mut world = SimulationWorld::default();
    let mut named = String::new();
    for (label, address, _) in names {
        world
            .network
            .names
            .push(wizexec::runtime::network::ScriptedName {
                name: format!("{label}.example"),
                answers: vec![vec![address.to_string()]],
                delay_ms: 0,
            });
        named += "    attempt(\"";
        named += label;
        named += "\", net.host(caps, \"";
        named += label;
        named += ".example\").unwrap(), 80)\n";
    }
    let source = LOCALHOST.replace("NAMED", &named).replace("PORT", "80");
    let (modules, checked) = checked(&source);
    let units = units(&modules);
    let launch = launch(&checked, &modules, &[]);
    let mut driver = world.driver(11, ExecutionProfile::default());
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    assert_eq!(outcome.failure, None);
    let stdout = driver.stdout_text();
    for (label, _, verdict) in names {
        assert!(
            stdout
                .lines()
                .any(|line| line.starts_with(&format!("{label}: {verdict}"))),
            "{label} {verdict}: {stdout}"
        );
    }
}

#[test]
fn a_scoped_grant_admits_the_literal_endpoint_and_refuses_every_other_port_and_name() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let source = LOCALHOST
        .replace("NAMED", "")
        .replace("PORT", &port.to_string());
    let flags = ["io".to_string(), format!("net.connect:127.0.0.1:{port}")];
    let run = host(&source, &flags);
    assert_eq!(run.failure, None);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines[0], "literal: connected");
    assert_eq!(lines[1], "other port: denied port 1");
    let named = r#"
import std.net

fn main(caps: Caps) uses io, net.connect {
    match net.host(caps, "example.com") {
        Ok(host) => match net.connect(host, 80) {
            Ok(socket) => close(socket)
            Err(_) => print("failed")
        }
        Err(net.Error.Denied(denial)) => print("denied {denial.required}")
        Err(_) => print("other")
    }
}
"#;
    let refused = host(
        named,
        &["io".to_string(), "net.connect:127.0.0.1".to_string()],
    );
    assert_eq!(
        refused.stdout,
        "denied net:example.com
"
    );
}

fn exchange(port: &str, request: &str) -> String {
    let mut stream = connect(port);
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn the_http_service_example_serves_greet_and_health_and_answers_bad_requests() {
    let source = SERVICE.replace("net.listen(host, 8080)", "net.listen(host, 0)");
    let flags = [
        "io",
        "secrets",
        "fs.read:.",
        "net.listen:127.0.0.1:0",
        "net.connect:127.0.0.1",
    ]
    .map(str::to_string);
    let running = start(&source, &flags);
    let port = running.after("listening on :");
    let token = running.after("preview token ");
    let get = |target: &str, header: &str| {
        exchange(
            &port,
            &format!("GET {target} HTTP/1.1\r\nhost: x\r\n{header}\r\n"),
        )
    };
    let greeted = get("/greet?name=Ada%20L", "");
    assert!(greeted.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(greeted.contains("content-type: application/json"));
    assert!(
        greeted.ends_with(r#"{"name":"Ada L","message":"Hello, Ada L!"}"#),
        "{greeted}"
    );
    let health = get("/health", "");
    assert!(health.starts_with("HTTP/1.1 200 OK\r\n") && health.ends_with("up"));
    let upstream = get("/upstream", "");
    assert!(upstream.starts_with("HTTP/1.1 200 OK\r\n") && upstream.ends_with("upstream: up"));
    assert!(get("/nope", "").starts_with("HTTP/1.1 404 Not Found\r\n"));
    let posted = exchange(
        &port,
        "POST /health HTTP/1.1\r\ncontent-length: 4\r\n\r\nping",
    );
    assert!(posted.starts_with("HTTP/1.1 200 OK\r\n"));
    let malformed = exchange(&port, "nonsense\r\n\r\n");
    assert!(
        malformed.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{malformed}"
    );
    let refused = get("/preview", "x-preview-token: not-the-token\r\n");
    assert!(
        refused.starts_with("HTTP/1.1 401 ") && refused.ends_with("the token does not match"),
        "{refused}"
    );
    let admitted = get(
        "/preview",
        &format!("x-preview-token: {}\r\n", token.trim()),
    );
    assert!(
        admitted.starts_with("HTTP/1.1 200 OK\r\n") && admitted.ends_with("preview preview"),
        "{admitted}"
    );
}
