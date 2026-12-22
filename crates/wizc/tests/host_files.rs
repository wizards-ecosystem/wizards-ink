//! Root-bound files: the `fs.File` lifetime matrix and the directory operations, on the real host and on the simulated one.

use std::path::Path;
use wizc::authority::CheckedLaunch;

use wizc::{interp, vm};
use wizexec::authority::Launch;
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{ProductionDriver, RuntimeDriver};

use wizc::project::{self, ModuleData};

mod support;

use support::scratch;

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
            "{:?}
{source}",
            tables.diagnostics
        );
    }
    (modules, checked)
}

struct Run {
    stdout: String,
    failure: Option<String>,
    code: u8,
    closes: usize,
    open: usize,
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

fn closes(trace: &[wizexec::runtime::EffectEvent]) -> usize {
    trace
        .iter()
        .filter(|event| event.operation.as_str().starts_with("fs.close:#"))
        .count()
}

fn host(source: &str, profile: ExecutionProfile) -> Run {
    host_on(source, profile, false)
}

fn host_on(source: &str, profile: ExecutionProfile, native: bool) -> Run {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = Launch::unflagged(&checked, &units).unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut stdout, &mut stderr).traced();
        let outcome = if native {
            let program = vm::compile_mono(&checked, &units).unwrap();
            let record = wizexec::authority::record::LaunchRecord {
                launch: Launch::unflagged_for(&program),
                profile,
            };
            let loaded = wizgen::load(&program, &record).unwrap();
            loaded.run(&mut driver)
        } else {
            vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
        };
        let (closes, open) = (closes(driver.effect_trace()), driver.open_files());
        drop(driver);
        Run {
            stdout: String::from_utf8(stdout).unwrap(),
            failure: outcome.failure,
            code: outcome.code,
            closes,
            open,
        }
    })
    .join()
    .unwrap()
}

const OPERATIONS: &str = include_str!("fixtures/embedded/programs/host_files/operations-01.wzi");

/// Only the creating user can open `path`: mode 0600, or a protected DACL of one entry for this user.
fn assert_owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(windows)]
    {
        let script = "$acl = Get-Acl -LiteralPath $env:A1_PATH; \
            $me = [System.Security.Principal.WindowsIdentity]::GetCurrent().User; \
            $rules = @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])); \
            'protected=' + $acl.AreAccessRulesProtected; \
            'count=' + $rules.Count; \
            'inherited=' + @($rules | Where-Object { $_.IsInherited }).Count; \
            'owner=' + @($rules | Where-Object { $_.IdentityReference -eq $me -and $_.AccessControlType -eq 'Allow' -and $_.FileSystemRights -eq 'FullControl' }).Count";
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("A1_PATH", path)
            .output()
            .unwrap();
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            report.lines().collect::<Vec<_>>(),
            ["protected=True", "count=1", "inherited=0", "owner=1"],
            "{}",
            path.display()
        );
    }
}

#[test]
fn files_open_read_write_lock_move_and_close_on_the_real_host() {
    let root = scratch("operations");
    let run = host(
        &OPERATIONS.replace("ROOT", &text(&root)),
        ExecutionProfile::default(),
    );
    assert_eq!(run.failure, None);
    assert_eq!(
        run.stdout,
        "wrote 11\nfirst 5\nrest 7\neof 0\nlock true false\nmoved true false\nlisted b.txt,deeper\nprivate ok\nstat 12 File\ngone false\n"
    );
    assert_eq!((run.open, run.closes), (0, 6));
    assert_owner_only(&root.join("private.key"));
    let _ = std::fs::remove_dir_all(root);
}

const OPEN: &str = include_str!("fixtures/embedded/programs/host_files/open-01.wzi");

fn lifetime(name: &str, body: &str, profile: ExecutionProfile) -> Run {
    let root = scratch(name);
    std::fs::write(root.join("in.txt"), "data").unwrap();
    let source = format!("{OPEN}{}", body.replace("ROOT", &text(&root)));
    let run = host(&source, profile);
    let _ = std::fs::remove_dir_all(root);
    run
}

fn closed_once(run: &Run, name: &str) {
    assert_eq!((run.closes, run.open), (1, 0), "{name}");
}

type Ending = fn(&Run) -> bool;

fn failed_with(run: &Run, text: &str) -> bool {
    run.failure
        .as_deref()
        .is_some_and(|failure| failure.contains(text))
}

#[test]
fn a_live_file_closes_once_however_the_function_ends() {
    let limited = wizexec::execution::ExecutionOptions {
        max_call_depth: 8,
        ..wizexec::execution::ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let default = ExecutionProfile::default();
    let cases: [(&str, &str, ExecutionProfile, Ending); 6] = [
        (
            "normal",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_the_function_returns-01.wzi"
            ),
            default,
            |run| {
                run.failure.is_none()
                    && run.stdout
                        == "4
"
            },
        ),
        (
            "try",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_try_fails-01.wzi"
            ),
            default,
            |run| {
                run.failure.is_none()
                    && run.stdout
                        == "true
"
            },
        ),
        (
            "panic",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_on_a_panic-01.wzi"
            ),
            default,
            |run| failed_with(run, "boom"),
        ),
        (
            "exit",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_the_program_exits-01.wzi"
            ),
            default,
            |run| run.code == 3,
        ),
        (
            "limit",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_at_the_resource_limit-01.wzi"
            ),
            limited,
            |run| run.failure.is_some(),
        ),
        (
            "cancel",
            include_str!(
                "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_its_task_is_cancelled-01.wzi"
            ),
            default,
            |run| failed_with(run, "sibling failed"),
        ),
    ];
    for (name, body, profile, ended) in cases {
        let run = lifetime(name, body, profile);
        assert!(ended(&run), "{name}: {:?} {}", run.failure, run.stdout);
        closed_once(&run, name);
    }
}

#[test]
fn a_call_after_a_file_closes_still_counts_toward_the_depth_limit() {
    let profile = wizexec::execution::ExecutionOptions {
        max_call_depth: 100,
        ..wizexec::execution::ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let root = scratch("depth_after_close");
    std::fs::write(root.join("in.txt"), "data").unwrap();
    let body = r#"
fn descend(dir: fs.Dir, left: Int) -> Int uses fs.read {
    if left == 0 {
        return 0
    }
    if true {
        let _file = open(dir).unwrap()
    }
    1 + descend(dir, left - 1)
}

fn main(caps: Caps) uses fs.read, io {
    let dir = fs.read_only(caps, "ROOT").unwrap()
    print("{descend(dir, 300)}")
}
"#;
    let source = format!("{OPEN}{}", body.replace("ROOT", &text(&root)));
    for native in [false, true] {
        let run = host_on(&source, profile, native);
        let failure = run.failure.expect("the depth limit ends the run");
        assert!(failure.contains("guest-call-depth"), "{failure}");
        assert_eq!((run.stdout.as_str(), run.open), ("", 0));
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_file_closes_when_the_close_that_holds_it_is_refused() {
    let profile = wizexec::execution::ExecutionOptions {
        max_memory: 1 << 20,
        ..wizexec::execution::ExecutionOptions::default()
    }
    .validate()
    .unwrap();
    let root = scratch("refused_close");
    std::fs::write(root.join("in.txt"), "data").unwrap();
    let body = r#"
resource Fuse {
    file: fs.File
}

fn close(fuse: Fuse) {
    match fuse {
        Fuse(file: file) => {
            let _next = Fuse(file: file)
        }
    }
}

fn burn(file: fs.File) {
    let _fuse = Fuse(file: file)
    panic("first")
}

fn main(caps: Caps) uses fs.read, io {
    let dir = fs.read_only(caps, "ROOT").unwrap()
    let file = open(dir).unwrap()
    match supervise { burn(file) } {
        Ok(_) => print("burned")
        Err(fault) => print("{fault.report()}")
    }
}
"#;
    let source = format!("{OPEN}{}", body.replace("ROOT", &text(&root)));
    for native in [false, true] {
        let run = host_on(&source, profile, native);
        closed_once(&run, if native { "native" } else { "VM" });
        assert!(run.stdout.contains("first"), "{}", run.stdout);
        assert!(run.stdout.contains("guest-memory"), "{}", run.stdout);
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Creating a symbolic link needs a privilege on Windows, so this runs on Unix hosts.
#[cfg(unix)]
#[test]
fn lstat_names_a_link_stat_follows_it_and_a_package_tree_refuses_it() {
    let root = scratch("links");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("app/src")).unwrap();
    std::fs::create_dir_all(root.join("app/dep/src")).unwrap();
    std::fs::write(root.join("target.txt"), "hello").unwrap();
    std::os::unix::fs::symlink("target.txt", root.join("link")).unwrap();
    let source = r#"import std.fs

fn main(caps: Caps) uses fs.read, io {
    let dir = fs.read_only(caps, "ROOT").unwrap()
    print("{fs.lstat(dir, "link").unwrap().kind} {fs.stat(dir, "link").unwrap().kind}")
}
"#;
    let run = host(
        &source.replace("ROOT", &text(&root)),
        ExecutionProfile::default(),
    );
    assert_eq!((run.failure, run.stdout.as_str()), (None, "Link File\n"));
    std::fs::write(
        root.join("app/wzi.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ndep = { path = \"dep\" }\n",
    )
    .unwrap();
    std::fs::write(root.join("app/src/main.wzi"), "fn main() {\n}\n").unwrap();
    std::fs::write(
        root.join("app/dep/wzi.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("../../../target.txt", root.join("app/dep/src/a.wzi")).unwrap();
    std::fs::write(
        root.join("app/wzi.lock"),
        format!(
            "lock = \"wizzy.lock-v1\"\ntoolchain = {{ version = \"0.3.0\" }}\nroot = {{ name = \"app\" }}\n\n[[package]]\nname = \"dep\"\nversion = \"0.1.0\"\nsource = \"path:dep\"\ntree = \"{}\"\ndependencies = []\nauthority = {{ declared = [], inferred = [] }}\nnative = []\nplugins = []\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let refused = project::load_project(&root.join("app"))
        .unwrap_err()
        .to_string();
    assert!(
        refused.starts_with("symlink-in-package: dep: "),
        "{refused}"
    );
    let _ = std::fs::remove_dir_all(root);
}
