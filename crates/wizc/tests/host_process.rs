//! Owned processes, pipes and host waits ([ADR-0185], [ADR-0186]): the test binary is its own child.
//! `harness = false`: with the environment variable set, `main` plays the child, so the output is only what the child prints.

use std::io::{Read, Write};

use std::panic::{AssertUnwindSafe, catch_unwind};

use std::process::ExitCode;

use std::time::{Duration, Instant};

use wizc::authority::Launch;

use wizc::execution::ExecutionProfile;

use wizc::project::{self, ModuleData};

use wizc::runtime::{EffectEvent, ProductionDriver, RuntimeDriver};

use wizc::{interp, vm};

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
        let launch = Launch::unflagged(&checked);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr);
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

fn a_panic_ends_the_child_and_its_descendants() {
    let run = read_first_report("tree", "io, process", "    panic(\"boom\")");
    assert!(run.failure.as_deref().is_some_and(|f| f.contains("boom")));
    assert_ended_once(&run);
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
            "a_panic_ends_the_child_and_its_descendants",
            a_panic_ends_the_child_and_its_descendants,
        ),
        (
            "two_tasks_read_a_childs_output_while_a_third_sends_on_a_channel",
            two_tasks_read_a_childs_output_while_a_third_sends_on_a_channel,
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
