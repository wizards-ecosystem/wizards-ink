use std::time::{Duration, Instant};

use super::*;

const MODE: &str = "WIZC_HOST_CHILD";
const ENTRY: &str = "runtime::host::tests::child_entry";

fn deadline() -> Instant {
    Instant::now() + Duration::from_mins(1)
}

fn wait_for(io: &mut HostIo, id: OpId) -> io::Result<Reply> {
    let end = deadline();
    loop {
        assert!(Instant::now() < end, "operation #{} never completed", id.0);
        for completion in io.complete(true) {
            if completion.op == id {
                return completion.result;
            }
        }
    }
}

fn start(io: &mut HostIo, mode: &str, extra: &[&str]) -> Spawned {
    let mut argv = vec!["child-name", "--exact", ENTRY, "--nocapture"];
    argv.extend(extra);
    let spec = SpawnSpec {
        exe: std::env::current_exe().unwrap().display().to_string(),
        argv: argv.into_iter().map(str::to_string).collect(),
        cwd: std::env::temp_dir().display().to_string(),
        env: vec![(MODE.to_string(), mode.to_string())],
        stdin: Stdio::Piped,
        stdout: Stdio::Piped,
        stderr: Stdio::Null,
    };
    match io.process(&ProcRequest::Spawn(spec)).unwrap() {
        ProcReply::Spawned(spawned) => spawned,
        other => panic!("{other:?}"),
    }
}

fn read(io: &mut HostIo, pipe: Handle, max: u64) -> Vec<u8> {
    let id = io.submit(&HostOp::Read { pipe, max });
    match wait_for(io, id).unwrap() {
        Reply::Bytes(bytes) => bytes,
        other => panic!("{other:?}"),
    }
}

fn read_until(io: &mut HostIo, pipe: Handle, marker: &str) -> String {
    let mut text = String::new();
    while !text.contains(marker) {
        let bytes = read(io, pipe, 4096);
        assert!(
            !bytes.is_empty(),
            "output ended before `{marker}`: {text:?}"
        );
        text.push_str(&String::from_utf8_lossy(&bytes));
    }
    text
}

fn marked(text: &str, key: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("@@{key}=")))
        .unwrap_or_else(|| panic!("no `{key}` line in {text:?}"))
        .trim_end()
        .to_string()
}

fn wait_exit(io: &mut HostIo, child: Handle) -> ExitStatus {
    let id = io.submit(&HostOp::Wait { child });
    match wait_for(io, id).unwrap() {
        Reply::Exit(status) => status,
        other => panic!("{other:?}"),
    }
}

fn identity(io: &mut HostIo, child: Handle) -> Identity {
    match io.process(&ProcRequest::Identity { child }).unwrap() {
        ProcReply::Identity(id) => id,
        other => panic!("{other:?}"),
    }
}

fn liveness(io: &mut HostIo, id: &Identity) -> Liveness {
    match io
        .process(&ProcRequest::Liveness { id: id.clone() })
        .unwrap()
    {
        ProcReply::Liveness(liveness) => liveness,
        other => panic!("{other:?}"),
    }
}

fn close(io: &mut HostIo, handle: Handle) {
    io.process(&ProcRequest::Close { handle }).unwrap();
}

fn alive(pid: i64) -> bool {
    let id = Identity {
        pid,
        start: -1,
        token: String::new(),
    };
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{}/stat", id.pid)).exists()
            && std::fs::read_to_string(format!("/proc/{}/stat", id.pid))
                .is_ok_and(|stat| !stat.contains(") Z "))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        // SAFETY: opening and probing a process by number has no preconditions.
        unsafe {
            let handle = OpenProcess(0x0010_0000, 0, id.pid as u32);
            if handle.is_null() {
                return false;
            }
            let exited = WaitForSingleObject(handle, 0) == 0;
            windows_sys::Win32::Foundation::CloseHandle(handle);
            !exited
        }
    }
}

#[test]
fn child_entry() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    match mode.as_str() {
        "report" => {
            let args: Vec<String> = std::env::args().collect();
            println!("@@argv={args:?}");
            println!("@@cwd={}", std::env::current_dir().unwrap().display());
            println!("@@path={}", std::env::var_os("PATH").is_some());
            println!(
                "@@extra={}",
                std::env::var("WIZC_EXTRA").unwrap_or_default()
            );
        }
        "upper" => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).unwrap();
            print!("{}", text.to_uppercase());
        }
        "exit7" => std::process::exit(7),
        "sleep" | "stubborn" | "tree" => {
            if mode == "stubborn" {
                #[cfg(unix)]
                // SAFETY: ignoring a signal is one system call with no memory effects.
                unsafe {
                    libc::signal(libc::SIGTERM, libc::SIG_IGN);
                }
            }
            if mode == "tree" {
                #[expect(
                    clippy::zombie_processes,
                    reason = "the test ends the tree through its owner"
                )]
                let grandchild = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", ENTRY, "--nocapture"])
                    .env(MODE, "sleep")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                println!("@@grandchild={}", grandchild.id());
            }
            println!("@@ready=1");
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut Vec::new());
            std::process::exit(0);
        }
        other => panic!("unknown child mode {other}"),
    }
}

#[test]
fn a_timer_completes_once_its_time_has_passed() {
    let mut io = HostIo::default();
    let id = io.submit(&HostOp::Sleep { ms: 30 });
    assert!(io.complete(false).is_empty());
    assert_eq!(io.outstanding(), 1);
    let begun = Instant::now();
    let done = io.complete(true);
    assert!(begun.elapsed() >= Duration::from_millis(25));
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].op, id);
    assert!(matches!(done[0].result, Ok(Reply::Done)));
    assert_eq!(io.outstanding(), 0);
}

#[test]
fn an_abandoned_timer_never_completes() {
    let mut io = HostIo::default();
    let id = io.submit(&HostOp::Sleep { ms: 5 });
    io.abandon(id);
    assert_eq!(io.outstanding(), 0);
    assert!(io.complete(true).is_empty());
}

#[test]
fn a_child_gets_the_exact_arguments_directory_and_environment() {
    let mut io = HostIo::default();
    let mut spec_args = vec!["a b", "c\"d", "e\\", "--", "tab\there", "unicode-\u{e9}"];
    spec_args.push("");
    let spawned = start(&mut io, "report", &spec_args);
    let output = read_until(&mut io, spawned.stdout.unwrap(), "@@extra=");
    let reported = marked(&output, "argv");
    let wanted: Vec<String> = ["child-name", "--exact", ENTRY, "--nocapture"]
        .into_iter()
        .chain(spec_args.iter().copied())
        .map(str::to_string)
        .collect();
    assert_eq!(reported, format!("{wanted:?}"));
    let reported_cwd = std::fs::canonicalize(marked(&output, "cwd")).unwrap();
    assert_eq!(
        reported_cwd,
        std::fs::canonicalize(std::env::temp_dir()).unwrap()
    );
    assert_eq!(marked(&output, "path"), "false");
    assert_eq!(marked(&output, "extra"), "");
    assert_eq!(wait_exit(&mut io, spawned.child), ExitStatus::Exited(0));
    close(&mut io, spawned.child);
    assert_eq!(io.open_handles(), 2);
    for pipe in [spawned.stdin, spawned.stdout].into_iter().flatten() {
        close(&mut io, pipe);
    }
    assert_eq!(io.open_handles(), 0);
}

#[test]
fn partial_reads_are_at_most_max_and_the_end_is_empty() {
    let mut io = HostIo::default();
    let spawned = start(&mut io, "upper", &[]);
    let (stdin, stdout) = (spawned.stdin.unwrap(), spawned.stdout.unwrap());
    let id = io.submit(&HostOp::Write {
        pipe: stdin,
        bytes: b"abcdefghij".to_vec(),
    });
    assert!(matches!(wait_for(&mut io, id), Ok(Reply::Count(10))));
    close(&mut io, stdin);
    let mut text = String::new();
    loop {
        let chunk = read(&mut io, stdout, 3);
        assert!(chunk.len() <= 3);
        if chunk.is_empty() {
            break;
        }
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(text.contains("ABCDEFGHIJ"), "{text:?}");
    assert!(read(&mut io, stdout, 3).is_empty());
    assert_eq!(wait_exit(&mut io, spawned.child), ExitStatus::Exited(0));
    close(&mut io, spawned.child);
    close(&mut io, stdout);
}

#[test]
fn a_wait_reports_the_exit_code() {
    let mut io = HostIo::default();
    let spawned = start(&mut io, "exit7", &[]);
    assert_eq!(wait_exit(&mut io, spawned.child), ExitStatus::Exited(7));
    close(&mut io, spawned.child);
}

#[test]
fn an_abandoned_read_is_dropped_and_closing_the_pipe_ends_the_child() {
    let mut io = HostIo::default();
    let spawned = start(&mut io, "sleep", &[]);
    let stdout = spawned.stdout.unwrap();
    read_until(&mut io, stdout, "@@ready=1");
    let id = io.submit(&HostOp::Read {
        pipe: stdout,
        max: 16,
    });
    assert_eq!(io.outstanding(), 1);
    io.abandon(id);
    assert_eq!(io.outstanding(), 0);
    assert!(io.complete(false).is_empty());
    close(&mut io, stdout);
    close(&mut io, spawned.child);
    close(&mut io, spawned.stdin.unwrap());
    assert_eq!(io.open_handles(), 0);
}

#[test]
fn closing_a_child_ends_it_and_the_grandchild_it_started() {
    let mut io = HostIo::default();
    let spawned = start(&mut io, "tree", &[]);
    let output = read_until(&mut io, spawned.stdout.unwrap(), "@@ready=1");
    let grandchild: i64 = marked(&output, "grandchild").parse().unwrap();
    let id = identity(&mut io, spawned.child);
    assert!(alive(grandchild));
    assert_eq!(liveness(&mut io, &id), Liveness::Live);
    close(&mut io, spawned.child);
    let end = deadline();
    while alive(grandchild) {
        assert!(Instant::now() < end, "the grandchild outlived its group");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(liveness(&mut io, &id), Liveness::Gone);
}

#[cfg(unix)]
#[test]
fn a_child_that_ignores_termination_is_killed_within_the_bound() {
    let mut io = HostIo::default();
    let spawned = start(&mut io, "stubborn", &[]);
    read_until(&mut io, spawned.stdout.unwrap(), "@@ready=1");
    let id = identity(&mut io, spawned.child);
    let begun = Instant::now();
    close(&mut io, spawned.child);
    assert!(begun.elapsed() < TERMINATE_GRACE + Duration::from_secs(5));
    assert_eq!(liveness(&mut io, &id), Liveness::Gone);
}

#[test]
fn termination_by_identity_never_acts_on_a_reused_process_number() {
    let mut io = HostIo::default();
    let canary = start(&mut io, "sleep", &[]);
    read_until(&mut io, canary.stdout.unwrap(), "@@ready=1");
    let real = identity(&mut io, canary.child);
    assert_eq!(liveness(&mut io, &real), Liveness::Live);
    let stranger = Identity {
        start: real.start + 1,
        ..real.clone()
    };
    assert_eq!(liveness(&mut io, &stranger), Liveness::Mismatched);
    io.process(&ProcRequest::Terminate {
        id: stranger.clone(),
    })
    .unwrap();
    assert!(alive(real.pid));
    assert_eq!(liveness(&mut io, &real), Liveness::Live);
    io.process(&ProcRequest::Terminate { id: real.clone() })
        .unwrap();
    let end = deadline();
    while liveness(&mut io, &real) == Liveness::Live {
        assert!(Instant::now() < end, "the terminated child stayed live");
        std::thread::sleep(Duration::from_millis(20));
    }
    close(&mut io, canary.child);
    assert_eq!(liveness(&mut io, &real), Liveness::Gone);
}

#[test]
fn a_missing_executable_is_a_start_failure() {
    let mut io = HostIo::default();
    let spec = SpawnSpec {
        exe: "definitely-not-an-installed-program".to_string(),
        argv: Vec::new(),
        cwd: ".".to_string(),
        env: Vec::new(),
        stdin: Stdio::Null,
        stdout: Stdio::Null,
        stderr: Stdio::Null,
    };
    let error = io.process(&ProcRequest::Spawn(spec)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(io.open_handles(), 0);
}
