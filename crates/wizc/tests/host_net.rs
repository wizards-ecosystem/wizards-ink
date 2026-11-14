//! Sockets, listeners and the resolved-address rule ([ADR-0188]): real loopback sockets on the production driver, scripted networks on the simulation driver.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wizc::authority::{Allowance, Launch};
use wizc::check::Checked;
use wizc::execution::ExecutionProfile;
use wizc::project::{self, ModuleData};
use wizc::runtime::network::admit;
use wizc::runtime::{
    EffectEvent, ProductionDriver, RuntimeDriver, ScheduleStrategy, ScriptedFault, SimulationDriver,
};
use wizc::vm::fault_matrix::{MatrixOptions, MatrixRequest, SimulationWorld};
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

#[test]
fn a_large_write_is_partial_and_reports_the_accepted_count() {
    let source = r#"
import std.net

fn main(caps: Caps) uses io, net.listen {
    let host = net.host(caps, "127.0.0.1").unwrap()
    var listener = net.listen(caps, net.Bind(host: host, port: 0)).unwrap()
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
    var at = 0
    var calls = 0
    while at < payload.len() {
        at += net.write(&socket, payload[at..payload.len()]).unwrap()
        calls += 1
    }
    print("wrote {at} in {calls}")
    close(socket)
    close(listener)
}
"#;
    let running = start(source, &[]);
    let mut peer = connect(&running.out.after("port="));
    std::thread::sleep(Duration::from_millis(300));
    let mut received = Vec::new();
    peer.read_to_end(&mut received).unwrap();
    assert_eq!(received.len(), 1024 << 14);
    assert!(received.iter().all(|byte| *byte == b'A'));
    let run = running.finish();
    assert_eq!(run.failure, None);
    let line = run
        .stdout
        .lines()
        .find(|line| line.starts_with("wrote "))
        .unwrap();
    let calls: usize = line.rsplit(' ').next().unwrap().parse().unwrap();
    assert!(calls > 1, "{line}: one write took it all");
    assert_eq!(run.leaked, 0);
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
    assert_eq!(run.leaked, 0);
    drop(listener);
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

fn world(json: &str) -> SimulationWorld {
    SimulationWorld::from_json(json).unwrap()
}

fn simulate(
    source: &str,
    world: &SimulationWorld,
    flags: &[String],
) -> (SimulationDriver, wizc::interp::RunOutcome) {
    let (modules, checked) = checked(source);
    let units = units(&modules);
    let launch = launch(&checked, flags);
    let mut driver = world.driver(11, ExecutionProfile::default());
    driver.strategy = ScheduleStrategy::Fifo;
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    (driver, outcome)
}

const REBINDING: &str = r#"{
    "network": {
        "names": [{"name": "api.example.com", "answers": [["93.184.216.34"], ["127.0.0.1"]]}],
        "servers": [
            {"address": "93.184.216.34", "port": 80, "response": ["public"]},
            {"address": "127.0.0.1", "port": 80, "response": ["internal"]}
        ]
    }
}"#;

const VISIT: &str = r#"
import std.net

fn visit(label: String, host: net.Host) uses io, net.connect {
    match net.connect(host, 80) {
        Ok(connection) => {
            var socket = connection
            let text = net.read(&socket, 64).unwrap().decode_utf8().unwrap()
            print("{label}: {text}")
            close(socket)
        }
        Err(net.Error.Denied(denial)) => print("{label}: denied {denial.required}")
        Err(_) => print("{label}: failed")
    }
}

fn main(caps: Caps) uses io, net.connect {
    let named = net.host(caps, "api.example.com").unwrap()
    visit("first", named)
    visit("second", named)
    LITERAL
    let (view, revoker) = revocable(named)
    close(revoker)
    visit("revoked", view)
}
"#;

#[test]
fn a_second_answer_that_is_loopback_is_denied_before_any_connect_and_a_literal_grant_admits_it() {
    let literal = "visit(\"literal\", net.host(caps, \"127.0.0.1\").unwrap())";
    let (driver, outcome) = simulate(&VISIT.replace("LITERAL", literal), &world(REBINDING), &[]);
    assert_eq!(outcome.failure, None);
    assert_eq!(
        driver.stdout,
        "first: public
second: denied 127.0.0.1
literal: internal
revoked: denied net.connect
"
    );
    assert_eq!(
        driver.network_transcripts().len(),
        2,
        "the denied name opened nothing"
    );
    assert_eq!(driver.open_process_handles(), 0);
}

#[test]
fn a_name_grant_stops_at_the_name_and_a_revoked_host_is_denied_without_asking_the_world() {
    let flags = [
        "io".to_string(),
        "net.connect:api.example.com:80".to_string(),
    ];
    let (driver, outcome) = simulate(&VISIT.replace("LITERAL", ""), &world(REBINDING), &flags);
    assert_eq!(outcome.failure, None);
    let lines: Vec<&str> = driver.stdout.lines().collect();
    assert_eq!(lines[0], "first: public");
    assert_eq!(lines[1], "second: denied 127.0.0.1");
    assert_eq!(lines[2], "revoked: denied net.connect");
    assert_eq!(driver.network_transcripts().len(), 1);
}

const CLIENT: &str = r#"
import std.http
import std.net

fn main(caps: Caps) uses io, net.connect {
    let host = net.host(caps, "api.example.com").unwrap()
    let api = http.Endpoint(scheme: SCHEME, host: host, port: 80, path_prefix: "/v1/")
    match http.get(api, "/v1/start") {
        Ok(body) => print("body {body}")
        Err(error) => print("error {http.message(error)}")
    }
}
"#;

fn names(answers: &str) -> String {
    format!(r#""names": [{{"name": "api.example.com", "answers": {answers}}}]"#)
}

fn reply(head: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {head}\\r\\ncontent-length: {}\\r\\n\\r\\n{body}",
        body.len()
    )
}

fn get_via(json: &str, scheme: &str) -> (SimulationDriver, String) {
    let source = CLIENT.replace("SCHEME", &format!("{scheme:?}"));
    let (driver, outcome) = simulate(&source, &world(json), &[]);
    assert_eq!(outcome.failure, None);
    let stdout = driver.stdout.clone();
    (driver, stdout)
}

fn endpoint(entries: &[String]) -> String {
    let servers: Vec<String> = entries
        .iter()
        .map(|entry| {
            format!(r#"{{"address": "93.184.216.34", "port": 80, "response": ["{entry}"]}}"#)
        })
        .collect();
    format!(
        r#"{{"network": {{{}, "servers": [{}]}}}}"#,
        names(r#"[["93.184.216.34"]]"#),
        servers.join(",")
    )
}

#[test]
fn a_redirect_goes_back_through_the_endpoint_and_the_request_is_well_formed() {
    let world = endpoint(&[
        reply("302 Found\\r\\nlocation: /v1/next", ""),
        reply("200 OK", "hello"),
    ]);
    let (driver, stdout) = get_via(&world, "http");
    assert_eq!(stdout, "body hello\n");
    let sent: Vec<String> = driver
        .network_transcripts()
        .iter()
        .map(|(_, bytes)| String::from_utf8(bytes.clone()).unwrap())
        .collect();
    assert_eq!(sent.len(), 2);
    assert!(
        sent[0].starts_with("GET /v1/start HTTP/1.1\r\nhost: api.example.com\r\n"),
        "{sent:?}"
    );
    assert!(sent[1].starts_with("GET /v1/next HTTP/1.1\r\n"), "{sent:?}");
    assert_eq!(driver.open_process_handles(), 0);
}

#[test]
fn a_redirect_that_leaves_the_host_the_prefix_or_the_scheme_is_invalid() {
    for (location, why) in [
        ("http://evil.example/v1/x", "which is not api.example.com"),
        ("/admin", "/admin is outside /v1/"),
        ("https://api.example.com/v1/x", "no TLS"),
    ] {
        let world = endpoint(&[reply(&format!("302 Found\\r\\nlocation: {location}"), "")]);
        let (driver, stdout) = get_via(&world, "http");
        assert!(stdout.starts_with("error invalid: "), "{stdout}");
        assert!(stdout.contains(why), "{stdout}");
        assert_eq!(driver.network_transcripts().len(), 1);
    }
    let (driver, stdout) = get_via(&endpoint(&[reply("200 OK", "x")]), "https");
    assert!(stdout.contains("needs TLS"), "{stdout}");
    assert!(driver.network_transcripts().is_empty());
}

#[test]
fn a_redirect_is_rechecked_against_the_address_the_name_resolves_to_by_then() {
    let world = format!(
        r#"{{"network": {{{}, "servers": [
            {{"address": "93.184.216.34", "port": 80, "response": ["{}"]}},
            {{"address": "127.0.0.1", "port": 80, "response": ["{}"]}}
        ]}}}}"#,
        names(r#"[["93.184.216.34"], ["127.0.0.1"]]"#),
        reply("302 Found\\r\\nlocation: /v1/next", ""),
        reply("200 OK", "internal"),
    );
    let (driver, stdout) = get_via(&world, "http");
    assert!(stdout.starts_with("error denied: "), "{stdout}");
    assert!(stdout.contains("127.0.0.1"), "{stdout}");
    assert_eq!(
        driver.network_transcripts().len(),
        1,
        "the loopback server was never reached"
    );
}

#[test]
fn a_rate_limit_carries_the_retry_hint_and_other_statuses_are_invalid() {
    let (_, stdout) = get_via(
        &endpoint(&[reply("429 Too Many Requests\\r\\nretry-after: 2", "")]),
        "http",
    );
    assert_eq!(stdout, "error rate limited, retry after 2000 ms\n");
    let (_, stdout) = get_via(&endpoint(&[reply("503 Service Unavailable", "")]), "http");
    assert_eq!(stdout, "error invalid: the server answered 503\n");
}

const SERVICE: &str = include_str!("../../../examples/v0.3/http_service.wzi");

const SERVICE_WORLD: &str = r#"{
    "network": {"clients": [
        {"request": ["GET /greet?name=Ada%20L HTTP/1.1\r\nhost: x\r\n\r\n"]},
        {"request": ["GET /health HTTP/1.1\r\n", "host: x\r\n\r\n"]},
        {"request": ["GET /nope HTTP/1.1\r\nhost: x\r\n\r\n"]},
        {"request": ["POST /health HTTP/1.1\r\ncontent-length: 4\r\n\r\nping"]},
        {"request": ["nonsense\r\n\r\n"]}
    ]}
}"#;

#[test]
fn a_service_whose_listener_never_hears_a_connection_ends_in_the_deadlock_verdict() {
    let (driver, outcome) = simulate(SERVICE, &SimulationWorld::default(), &[]);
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

#[test]
fn the_http_service_example_serves_greet_and_health_and_answers_bad_requests() {
    let (driver, outcome) = simulate(SERVICE, &world(SERVICE_WORLD), &[]);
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
    let answers: Vec<String> = driver
        .network_transcripts()
        .iter()
        .map(|(_, bytes)| String::from_utf8(bytes.clone()).unwrap())
        .collect();
    assert_eq!(answers.len(), 5);
    assert!(answers[0].starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(answers[0].contains("content-type: application/json"));
    assert!(
        answers[0].ends_with(r#"{"name":"Ada L","message":"Hello, Ada L!"}"#),
        "{}",
        answers[0]
    );
    assert!(answers[1].starts_with("HTTP/1.1 200 OK\r\n") && answers[1].ends_with("up"));
    assert!(answers[2].starts_with("HTTP/1.1 404 Not Found\r\n"));
    assert!(answers[3].starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(
        answers[4].starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{}",
        answers[4]
    );
}

#[test]
fn a_handler_that_panics_answers_500_and_the_next_connection_is_still_served() {
    let source = r#"
import std.http
import std.net

fn handle(req: http.Request) -> http.Response {
    if req.path() == "/boom" {
        panic("boom")
    }
    http.ok("fine")
}

fn main(caps: Caps) uses net.listen {
    let host = net.host(caps, "127.0.0.1").unwrap()
    let listener = net.listen(caps, net.Bind(host: host, port: 9000)).unwrap()
    http.serve(listener, handle)
}
"#;
    let world = world(
        r#"{"network": {"clients": [
            {"request": ["GET /boom HTTP/1.1\r\n\r\n"]},
            {"request": ["GET /ok HTTP/1.1\r\n\r\n"]}
        ]}}"#,
    );
    let (driver, _) = simulate(source, &world, &[]);
    let answers: Vec<String> = driver
        .network_transcripts()
        .iter()
        .map(|(_, bytes)| String::from_utf8(bytes.clone()).unwrap())
        .collect();
    assert!(answers[0].starts_with("HTTP/1.1 500 "), "{answers:?}");
    assert!(answers[1].starts_with("HTTP/1.1 200 OK") && answers[1].ends_with("fine"));
}

#[test]
fn cancellation_during_resolution_or_connect_abandons_the_attempt_and_leaks_nothing() {
    let slow_name = world(
        r#"{"network": {
            "names": [{"name": "slow.example.com", "answers": [["93.184.216.34"]], "delayMs": 5000}],
            "servers": [{"address": "93.184.216.34", "port": 80, "response": ["late"]}]
        }}"#,
    );
    let slow_connect = world(
        r#"{"network": {
            "names": [{"name": "slow.example.com", "answers": [["93.184.216.34"]]}],
            "servers": [{"address": "93.184.216.34", "port": 80, "response": ["late"]}]
        }}"#,
    );
    let source = r#"
import std.net

fn dial(handed: Delegated<net.Host>) uses io, net.connect {
    match net.connect(receive(handed), 80) {
        Ok(socket) => {
            print("unexpected")
            close(socket)
        }
        Err(_) => print("unexpected failure")
    }
}

fn boom() {
    panic("boom")
}

fn main(caps: Caps) uses io, net.connect {
    let host = net.host(caps, "slow.example.com").unwrap()
    scope {
        let _ = spawn dial(delegate(host))
        let _ = spawn boom()
    }
}
"#;
    for (world, delayed) in [(&slow_name, false), (&slow_connect, true)] {
        let (modules, checked) = checked(source);
        let units = units(&modules);
        let launch = launch(&checked, &[]);
        let mut driver = world.driver(11, ExecutionProfile::default());
        driver.strategy = ScheduleStrategy::Fifo;
        if delayed {
            driver.script_fault(ScriptedFault::delay("net.connect", 1, 5000));
        }
        let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
        assert!(
            outcome
                .failure
                .as_deref()
                .is_some_and(|f| f.contains("boom")),
            "{:?}",
            outcome.failure
        );
        assert!(!driver.stdout.contains("unexpected"));
        assert_eq!(driver.open_process_handles(), 0);
        assert_eq!(driver.outstanding_operations(), 0);
        assert!(driver.network_transcripts().is_empty());
        assert!(
            driver
                .effect_trace()
                .iter()
                .any(|event| event.operation.as_str().starts_with("host.abandon:#"))
        );
    }
}

#[test]
fn scripted_network_runs_replay_exactly_under_a_seed() {
    let literal = "visit(\"literal\", net.host(caps, \"127.0.0.1\").unwrap())";
    let source = VISIT.replace("LITERAL", literal);
    let world = world(REBINDING);
    let (first, _) = simulate(&source, &world, &[]);
    let mut replay = world.replay(first.recording());
    let (modules, checked) = checked(&source);
    let units = units(&modules);
    let launch = launch(&checked, &[]);
    let again = vm::run_main_with_driver(&checked, &units, &launch, &mut replay);
    assert_eq!(again.failure, None);
    assert_eq!(replay.divergence(), None);
    assert_eq!(replay.stdout, first.stdout);
}

const MATRIX: &str = r#"
import std.net

test "a client reads a reply" (caps: Caps) {
    let host = net.host(caps, "93.184.216.34").unwrap()
    match net.connect(host, 80) {
        Ok(connection) => {
            var socket = connection
            let _ = net.read(&socket, 16)
            close(socket)
        }
        Err(_) => {}
    }
}

test "a server accepts and reads a request" (caps: Caps) {
    let host = net.host(caps, "127.0.0.1").unwrap()
    match net.listen(caps, net.Bind(host: host, port: 9000)) {
        Ok(listening) => {
            var listener = listening
            match net.accept(&listener) {
                Ok(connection) => {
                    var socket = connection
                    let _ = net.read(&socket, 16)
                    close(socket)
                }
                Err(_) => {}
            }
            close(listener)
        }
        Err(_) => {}
    }
}
"#;

#[test]
fn the_fault_matrix_reaches_listen_connect_accept_and_read() {
    let world = world(
        r#"{"network": {
            "servers": [{"address": "93.184.216.34", "port": 80, "response": ["hello"]}],
            "clients": [{"request": ["ping"]}]
        }}"#,
    );
    let (modules, checked) = checked(MATRIX);
    let units = units(&modules);
    let program = vm::compile(&checked, &units).unwrap();
    let mut reached = Vec::new();
    for test in 0..2 {
        let request = MatrixRequest {
            test,
            seed: 3,
            profile: ExecutionProfile::default(),
            world: &world,
            options: MatrixOptions::default(),
            allowance: &Allowance::default(),
            assess_publication: None,
        };
        let report = vm::fault_matrix::run(&program, &checked, &units, request)
            .unwrap()
            .report
            .unwrap();
        assert!(
            report.baseline.facts.failure.is_none(),
            "{:?}",
            report.baseline.facts
        );
        for case in &report.cases {
            let target = case.target.as_ref().unwrap();
            assert!(case.complete, "{:?}", case.incomplete_reasons);
            reached.push(target.operation.clone());
        }
    }
    for prefix in ["net.listen:", "net.connect:", "net.accept:", "net.read:"] {
        assert!(
            reached
                .iter()
                .any(|operation| operation.starts_with(prefix)),
            "{prefix} was not reached: {reached:?}"
        );
    }
}

#[test]
fn only_an_address_a_grant_spelled_by_name_never_reaches_an_internal_network() {
    let address = |text: &str| text.parse::<IpAddr>().unwrap();
    for internal in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.9",
        "192.168.1.1",
        "169.254.169.254",
        "0.0.0.0",
        "100.64.0.1",
        "255.255.255.255",
        "224.0.0.1",
        "::1",
        "::",
        "fe80::1",
        "fc00::1",
        "ff02::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
    ] {
        assert!(
            admit("example.com", address(internal)).is_err(),
            "{internal}"
        );
    }
    for public in [
        "93.184.216.34",
        "8.8.8.8",
        "2606:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        assert!(admit("example.com", address(public)).is_ok(), "{public}");
    }
    assert!(admit("127.0.0.1", address("127.0.0.1")).is_ok());
    assert!(admit("[::1]", address("::1")).is_ok());
    assert!(admit("127.0.0.1", address("10.0.0.1")).is_err());
    assert!(admit("10.0.0.1", address("127.0.0.1")).is_err());
}

#[test]
fn net_grants_name_a_host_and_a_port_and_refuse_everything_else() {
    let world = wizc::check::world::World::new();
    let parse = |grant: &str| Allowance::parse(&world, &[grant.to_string()], false);
    for good in [
        "net:example.com",
        "net:example.com:443",
        "net.connect:127.0.0.1:8080",
        "net.connect:[::1]:8080",
        "net.listen:127.0.0.1:0",
        "net.listen:[::1]:9000",
        "net",
        "net.connect",
        "net.listen",
    ] {
        assert!(parse(good).is_ok(), "{good}");
    }
    for bad in [
        "net:",
        "net.listen:127.0.0.1",
        "net.connect:exa mple.com",
        "net.connect:host:99999",
        "net.connect:host:port",
        "net.connect:[host]:80",
        "net.connect:/path",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}
