//! Owned processes, pipes and host waits ([ADR-0185], [ADR-0186]): the test binary is its own child.
//! `harness = false`: with the environment variable set, `main` plays the child, so the output is only what the child prints.

use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use wizc::authority::CheckedLaunch;

use wizc::project::{self, ModuleData};
use wizc::vm::fault_matrix::SimulationWorld;
use wizc::{interp, vm};
use wizexec::authority::Launch;
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{EffectEvent, ProductionDriver, RuntimeDriver, SimulationDriver};

const MODE: &str = "WZ_CHILD";

fn child(mode: &str) {
    match mode {
        "report" => {
            let args: Vec<String> = std::env::args().collect();
            println!("argv={args:?}");
            println!("cwd={}", std::env::current_dir().unwrap().display());
            println!("path={}", std::env::var_os("PATH").is_some());
            println!("extra={}", std::env::var("WZ_EXTRA").unwrap_or_default());
        }
        "chatter" => {
            std::thread::sleep(Duration::from_millis(150));
            print!("hello");
            std::io::stdout().flush().unwrap();
            eprint!("oops!!");
        }
        "echo" => {
            let mut text = Vec::new();
            std::io::stdin().read_to_end(&mut text).unwrap();
            std::io::stdout().write_all(&text).unwrap();
        }
        "stall" => {
            println!("ready");
            std::io::stdout().flush().unwrap();
            stall();
        }
        "tree" | "stubborn" => {
            if mode == "stubborn" {
                #[cfg(unix)]
                // SAFETY: ignoring a signal is one system call with no memory effects.
                unsafe {
                    libc::signal(libc::SIGTERM, libc::SIG_IGN);
                }
            }
            #[expect(
                clippy::zombie_processes,
                reason = "the test ends the tree through its owner"
            )]
            let grandchild = std::process::Command::new(std::env::current_exe().unwrap())
                .env(MODE, "stall")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            print!("grandchild={}\nready\n", grandchild.id());
            std::io::stdout().flush().unwrap();
            stall();
        }
        "exit" => std::process::exit(std::env::var("WZ_CODE").unwrap().parse().unwrap()),
        other => panic!("unknown child mode {other}"),
    }
}

/// Blocks until the parent's end of stdin closes, which is when the parent dies or closes the child.
fn stall() -> ! {
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    std::process::exit(0)
}

fn slash(path: impl std::fmt::Display) -> String {
    path.to_string().replace('\\', "/")
}

fn source(program: &str) -> String {
    program
        .replace("EXE", &slash(std::env::current_exe().unwrap().display()))
        .replace("TMP", &slash(std::env::temp_dir().display()))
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

fn host(program: &str, profile: ExecutionProfile) -> Run {
    let source = source(program);
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = Launch::unflagged(&checked, &units).unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr).traced();
        let outcome = vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile);
        let (leaked, trace) = (
            driver.leaked_process_handles(),
            driver.effect_trace().to_vec(),
        );
        drop(driver);
        Run {
            stdout: String::from_utf8(stdout).unwrap(),
            failure: outcome.failure,
            leaked,
            trace,
        }
    })
    .join()
    .unwrap()
}

fn alive(pid: i64) -> bool {
    #[cfg(unix)]
    {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| !stat.contains(") Z ") && !stat.contains(") X "))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        // SAFETY: opening and probing a process by number has no preconditions.
        unsafe {
            let handle = OpenProcess(0x0010_0000, 0, pid as u32);
            if handle.is_null() {
                return false;
            }
            let exited = WaitForSingleObject(handle, 0) == 0;
            CloseHandle(handle);
            !exited
        }
    }
}

fn gone_soon(pid: i64) {
    let end = Instant::now() + Duration::from_secs(30);
    while alive(pid) {
        assert!(Instant::now() < end, "process {pid} outlived its owner");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn number(text: &str, key: &str) -> i64 {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no `{key}` in {text:?}"))
        .trim()
        .parse()
        .unwrap()
}

const REPORT: &str = r#"
import std.process

fn main(caps: Caps) uses io, process {
    let runner = process.runner(caps)
    let cmd = process.Command(
        exe: "EXE",
        argv: ["child-name", "a b", "c\"d", "e\\", "", "tab\there"],
        cwd: "TMP",
        env: [("WZ_CHILD", "report"), ("WZ_EXTRA", "kept")],
        stdin: process.Stdio.Null,
        stdout: process.Stdio.Piped,
        stderr: process.Stdio.Null,
    )
    var child = process.spawn(runner, cmd).unwrap()
    var out = process.take_stdout(&child).unwrap()
    var text = ""
    loop {
        let chunk = process.read(&out, 4096).unwrap()
        if chunk.len() == 0 {
            break
        }
        text = "{text}{chunk.decode_utf8().unwrap()}"
    }
    close(out)
    print(text)
    print("status: {process.wait(child).unwrap()}")
}
"#;

fn the_child_gets_the_exact_arguments_directory_and_environment() {
    let run = host(REPORT, ExecutionProfile::default());
    assert_eq!(run.failure, None);
    let lines: Vec<&str> = run.stdout.lines().collect();
    let wanted = ["child-name", "a b", "c\"d", "e\\", "", "tab\there"];
    assert_eq!(lines[0], format!("argv={wanted:?}"));
    assert_eq!(
        std::fs::canonicalize(lines[1].strip_prefix("cwd=").unwrap()).unwrap(),
        std::fs::canonicalize(std::env::temp_dir()).unwrap()
    );
    assert_eq!(
        &lines[2..],
        ["path=false", "extra=kept", "", "status: Exited(0)"]
    );
    assert_eq!(run.leaked, 0);
}

fn program(mode: &str, stdin: &str, uses: &str, body: &str) -> String {
    format!(
        r#"
import std.process

fn drain(source: process.Pipe, label: String, out: Channel<String>) uses process {{
    var p = source
    var total = 0
    loop {{
        let chunk = process.read(&p, 4).unwrap()
        if chunk.len() == 0 {{
            break
        }}
        total += chunk.len()
    }}
    close(p)
    out.send("{{label}} {{total}}")
}}

fn tick(out: Channel<String>) {{
    for n in 0..3 {{
        out.send("tick {{n}}")
    }}
}}

fn reader(source: process.Pipe) uses io, process {{
    var p = source
    let first = process.read(&p, 16)
    print("unexpected {{first.is_ok()}}")
    close(p)
}}

fn boom() {{
    panic("boom")
}}

fn descend(depth: Int) -> Int {{
    descend(depth + 1) + 1
}}

fn main(caps: Caps) uses {uses} {{
    let runner = process.runner(caps)
    let cmd = process.Command(
        exe: "EXE",
        argv: ["child-name"],
        cwd: "TMP",
        env: [("WZ_CHILD", "{mode}")],
        stdin: process.Stdio.{stdin},
        stdout: process.Stdio.Piped,
        stderr: process.Stdio.Piped,
    )
    var child = process.spawn(runner, cmd).unwrap()
{body}
}}
"#
    )
}

fn two_tasks_read_a_childs_output_while_a_third_sends_on_a_channel() {
    let run = host(
        &program(
            "chatter",
            "Null",
            "io, process",
            r#"
    let out: Channel<String> = channel(8)
    let standard = process.take_stdout(&child).unwrap()
    let diagnostic = process.take_stderr(&child).unwrap()
    scope {
        let _ = spawn drain(standard, "out", out)
        let _ = spawn drain(diagnostic, "err", out)
        let _ = spawn tick(out)
    }
    for _ in 0..5 {
        print(out.receive().unwrap())
    }
    print("status: {process.wait(child).unwrap()}")"#,
        ),
        ExecutionProfile::default(),
    );
    assert_eq!(run.failure, None);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines[..3], ["tick 0", "tick 1", "tick 2"], "{lines:?}");
    let mut reads = [lines[3], lines[4]];
    reads.sort_unstable();
    assert_eq!(reads, ["err 6", "out 5"]);
    assert_eq!(lines[5], "status: Exited(0)");
    assert_eq!(run.leaked, 0);
}

fn read_first_report(mode: &str, uses: &str, rest: &str) -> Run {
    host(
        &program(
            mode,
            "Piped",
            uses,
            &format!(
                r"
    var out = process.take_stdout(&child).unwrap()
    let first = process.read(&out, 64).unwrap()
    print(first.decode_utf8().unwrap())
{rest}"
            ),
        ),
        ExecutionProfile::default(),
    )
}

fn assert_ended_once(run: &Run) {
    let pid = number(&run.stdout, "grandchild");
    gone_soon(pid);
    assert_eq!(run.leaked, 0, "{:?}", run.trace);
    assert_eq!(
        run.count("process.close:#"),
        4,
        "three pipes and a child close once each"
    );
}

fn a_runner_probes_and_terminates_only_children_it_started() {
    let run = host(
        &program(
            "stall",
            "Piped",
            "io, process",
            r#"
    let id = process.identity(child)
    let forged = process.Identity(pid: id.pid, start: id.start, token: "forged")
    print("liveness denied {process.liveness(runner, forged).is_err()}")
    print("terminate denied {process.terminate(runner, forged).is_err()}")
    let other = process.runner(caps)
    print("other liveness denied {process.liveness(other, id).is_err()}")
    print("other terminate denied {process.terminate(other, id).is_err()}")
    print("known {process.liveness(runner, id).unwrap()}")"#,
        ),
        ExecutionProfile::default(),
    );
    assert_eq!(run.failure, None);
    assert_eq!(
        run.stdout.lines().collect::<Vec<_>>(),
        [
            "liveness denied true",
            "terminate denied true",
            "other liveness denied true",
            "other terminate denied true",
            "known Live"
        ]
    );
    assert_eq!(run.count("process.liveness:"), 1);
    assert_eq!(run.count("process.terminate:"), 0);
    assert_eq!(run.leaked, 0);
}

fn a_panic_ends_the_child_and_its_descendants() {
    let run = read_first_report("tree", "io, process", "    panic(\"boom\")");
    assert!(run.failure.as_deref().is_some_and(|f| f.contains("boom")));
    assert_ended_once(&run);
}

fn partial_chunks_are_at_most_max_and_the_end_is_empty() {
    let run = host(
        &program(
            "echo",
            "Piped",
            "io, process",
            r#"
    var input = process.take_stdin(&child).unwrap()
    var output = process.take_stdout(&child).unwrap()
    print("sent {process.write(&input, "abcdefghij".encode_utf8()).unwrap()}")
    close(input)
    var sizes: List<Int> = []
    loop {
        let chunk = process.read(&output, 3).unwrap()
        if chunk.len() == 0 {
            break
        }
        sizes.push(chunk.len())
    }
    print("sizes {sizes}")
    print("most {sizes.max().unwrap()}")
    print("total {sizes.sum()}")
    close(output)"#,
        ),
        ExecutionProfile::default(),
    );
    assert_eq!(run.failure, None);
    let lines: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(lines[0], "sent 10");
    assert!(
        lines[2]
            .strip_prefix("most ")
            .unwrap()
            .parse::<i64>()
            .unwrap()
            <= 3
    );
    assert_eq!(lines[3], "total 10");
    assert_eq!(run.leaked, 0);
}

fn cancellation_abandons_a_parked_read_and_ends_the_child_and_its_descendants() {
    let run = read_first_report(
        "tree",
        "io, process",
        r"
    scope {
        let _ = spawn reader(out)
        let _ = spawn boom()
    }",
    );
    assert!(
        run.failure.as_deref().is_some_and(|f| f.contains("boom")),
        "{:?}",
        run.failure
    );
    assert!(run.count("host.abandon:#") >= 1, "{:?}", run.trace);
    assert!(!run.stdout.contains("unexpected"));
    assert_ended_once(&run);
}

const EMIT: &str = r#"
import std.process

fn drain(source: process.Pipe, label: String, out: Channel<String>) uses process {
    var p = source
    var sizes = ""
    loop {
        let chunk = process.read(&p, 4).unwrap()
        if chunk.len() == 0 {
            break
        }
        sizes = "{sizes}{chunk.len()} "
    }
    close(p)
    out.send("{label} {sizes}")
}

fn main(caps: Caps) uses io, process {
    let runner = process.runner(caps)
    let cmd = process.Command(
        exe: "./emit",
        argv: ["emit", "3"],
        cwd: ".",
        env: [],
        stdin: process.Stdio.Null,
        stdout: process.Stdio.Piped,
        stderr: process.Stdio.Piped,
    )
    var child = match process.spawn(runner, cmd) {
        Ok(started) => started
        Err(_) => {
            print("start failed")
            return
        }
    }
    let out: Channel<String> = channel(4)
    let standard = process.take_stdout(&child).unwrap()
    let diagnostic = process.take_stderr(&child).unwrap()
    scope {
        let _ = spawn drain(standard, "out", out)
        let _ = spawn drain(diagnostic, "err", out)
    }
    var lines: List<String> = []
    lines.push(out.receive().unwrap())
    lines.push(out.receive().unwrap())
    lines.sort()
    for line in lines {
        print(line)
    }
    print("status: {process.wait(child).unwrap()}")
}
"#;

const WORLD: &str = r#"{"processes":[{"exe":"./emit","stdout":["abcd","efg"],"stderr":["warning"],"code":3,"delayMs":5}]}"#;

fn simulate(world: &str) -> (SimulationDriver, wizexec::interp::RunOutcome) {
    let world = SimulationWorld::from_json(world).unwrap();
    let (modules, checked) = checked(EMIT);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let mut driver = world.driver(11, ExecutionProfile::default());
    let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut driver);
    (driver, outcome)
}

fn scripted_children_replay_exactly_under_a_seed() {
    let (first, outcome) = simulate(WORLD);
    assert_eq!(outcome.failure, None);
    assert_eq!(
        first.stdout_text(),
        "err 4 3 \nout 4 3 \nstatus: Exited(3)\n"
    );
    assert_eq!(first.outstanding_operations(), 0);
    let recording = first.recording();
    assert!(
        recording
            .effects
            .iter()
            .any(|event| event.operation.as_str().starts_with("host.complete:#"))
    );
    let world = SimulationWorld::from_json(WORLD).unwrap();
    let mut replay = world.replay(recording);
    let (modules, checked) = checked(EMIT);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let again = vm::run_main_with_driver(&checked, &units, &launch, &mut replay);
    assert_eq!(again.failure, None);
    assert_eq!(replay.divergence(), None);
    assert_eq!(replay.stdout, first.stdout);
}

fn main() -> ExitCode {
    if let Ok(mode) = std::env::var(MODE) {
        child(&mode);
        return ExitCode::SUCCESS;
    }
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let tests: Vec<(&str, fn())> = vec![
        (
            "the_child_gets_the_exact_arguments_directory_and_environment",
            the_child_gets_the_exact_arguments_directory_and_environment,
        ),
        (
            "a_runner_probes_and_terminates_only_children_it_started",
            a_runner_probes_and_terminates_only_children_it_started,
        ),
        (
            "a_panic_ends_the_child_and_its_descendants",
            a_panic_ends_the_child_and_its_descendants,
        ),
        (
            "two_tasks_read_a_childs_output_while_a_third_sends_on_a_channel",
            two_tasks_read_a_childs_output_while_a_third_sends_on_a_channel,
        ),
        (
            "partial_chunks_are_at_most_max_and_the_end_is_empty",
            partial_chunks_are_at_most_max_and_the_end_is_empty,
        ),
        (
            "cancellation_abandons_a_parked_read_and_ends_the_child_and_its_descendants",
            cancellation_abandons_a_parked_read_and_ends_the_child_and_its_descendants,
        ),
        (
            "scripted_children_replay_exactly_under_a_seed",
            scripted_children_replay_exactly_under_a_seed,
        ),
    ];
    let mut failed = Vec::new();
    for (name, test) in tests {
        if !filters.is_empty() && !filters.iter().any(|filter| name.contains(filter.as_str())) {
            continue;
        }
        if catch_unwind(AssertUnwindSafe(test)).is_ok() {
            println!("test {name} ... ok");
        } else {
            println!("test {name} ... FAILED");
            failed.push(name);
        }
    }
    if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        println!("failed: {failed:?}");
        ExitCode::FAILURE
    }
}
