//! Root-bound files: the `fs.File` lifetime matrix and the directory operations, on the real host and on the simulated one.

use std::path::{Path, PathBuf};

use wizc::authority::Launch;
use wizc::execution::ExecutionProfile;
use wizc::runtime::{ProductionDriver, RuntimeDriver, ScheduleStrategy, SimulationDriver};
use wizc::{interp, vm};

use wizc::project::{self, ModuleData};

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
    code: u8,
    failure: Option<String>,
    closes: usize,
    open: usize,
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizc-host-files-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

fn closes(trace: &[wizc::runtime::EffectEvent]) -> usize {
    trace
        .iter()
        .filter(|event| event.operation.as_str().starts_with("fs.close:#"))
        .count()
}

fn host(source: &str, use_vm: bool, profile: ExecutionProfile) -> Run {
    host_with(source, use_vm, profile, Vec::new())
}

fn host_with(source: &str, use_vm: bool, profile: ExecutionProfile, args: Vec<String>) -> Run {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = checked(&source);
        let units = units(&modules);
        let launch = Launch::unflagged(&checked);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(args, 7, &mut stdout, &mut stderr);
        let outcome = if use_vm {
            vm::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
        } else {
            interp::run_main_with_profile(&checked, &units, &launch, &mut driver, profile)
        };
        let (closes, open) = (closes(driver.effect_trace()), driver.open_files());
        drop(driver);
        Run {
            stdout: String::from_utf8(stdout).unwrap(),
            code: outcome.code,
            failure: outcome.failure,
            closes,
            open,
        }
    })
    .join()
    .unwrap()
}

fn both(source: &str) -> Run {
    let walked = host(source, false, ExecutionProfile::default());
    let compiled = host(source, true, ExecutionProfile::default());
    assert_eq!(walked.stdout, compiled.stdout, "the backends disagreed");
    assert_eq!(walked.failure, compiled.failure);
    assert_eq!(
        (walked.closes, walked.open),
        (compiled.closes, compiled.open)
    );
    compiled
}

const OPERATIONS: &str = include_str!("fixtures/embedded/programs/host_files/operations-01.wzi");

#[test]
fn files_open_read_write_lock_move_and_close_on_the_real_host() {
    let root = scratch("operations");
    let run = both(&OPERATIONS.replace("ROOT", &text(&root)));
    let private = if cfg!(unix) {
        "private ok"
    } else {
        "private Unsupported"
    };
    assert_eq!(run.failure, None);
    assert_eq!(
        run.stdout,
        format!(
            "wrote 11\nfirst 5\nrest 7\neof 0\nlock true false\nmoved true false\nlisted b.txt,deeper\n{private}\nstat 12 false\ngone false\n"
        )
    );
    assert_eq!((run.open, run.closes), (0, 5 + usize::from(cfg!(unix))));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join("private.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(root);
}

const OPEN: &str = include_str!("fixtures/embedded/programs/host_files/open-01.wzi");

fn lifetime(name: &str, body: &str, profile: ExecutionProfile, vm_only: bool) -> Run {
    let root = scratch(name);
    std::fs::write(root.join("in.txt"), "data").unwrap();
    let source = format!("{OPEN}{}", body.replace("ROOT", &text(&root)));
    let run = if vm_only {
        host(&source, true, profile)
    } else {
        let walked = host(&source, false, profile);
        let compiled = host(&source, true, profile);
        assert_eq!(walked.failure, compiled.failure, "{name}");
        assert_eq!(
            (walked.closes, walked.open),
            (compiled.closes, compiled.open),
            "{name}"
        );
        compiled
    };
    let _ = std::fs::remove_dir_all(root);
    run
}

fn closed_once(run: &Run, name: &str) {
    assert_eq!((run.closes, run.open), (1, 0), "{name}");
}

#[test]
fn a_live_file_closes_once_when_the_function_returns() {
    let run = lifetime(
        "normal",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_the_function_returns-01.wzi"
        ),
        ExecutionProfile::default(),
        false,
    );
    assert_eq!(run.failure, None);
    assert_eq!(run.stdout, "4\n");
    closed_once(&run, "normal");
}

#[test]
fn a_live_file_closes_once_when_try_fails() {
    let run = lifetime(
        "try",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_try_fails-01.wzi"
        ),
        ExecutionProfile::default(),
        false,
    );
    assert_eq!(run.failure, None);
    assert_eq!(run.stdout, "true\n");
    closed_once(&run, "try");
}

#[test]
fn a_live_file_closes_once_on_a_panic() {
    let run = lifetime(
        "panic",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_on_a_panic-01.wzi"
        ),
        ExecutionProfile::default(),
        false,
    );
    assert!(
        run.failure
            .as_deref()
            .is_some_and(|failure| failure.contains("boom"))
    );
    closed_once(&run, "panic");
}

#[test]
fn a_live_file_closes_once_when_the_program_exits() {
    let run = lifetime(
        "exit",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_the_program_exits-01.wzi"
        ),
        ExecutionProfile::default(),
        false,
    );
    assert_eq!(run.code, 3);
    closed_once(&run, "exit");
}

#[test]
fn a_live_file_closes_once_at_the_resource_limit() {
    let profile = wizc::execution::ExecutionOptions { max_call_depth: 8 }
        .validate()
        .unwrap();
    let run = lifetime(
        "limit",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_at_the_resource_limit-01.wzi"
        ),
        profile,
        false,
    );
    assert!(run.failure.is_some());
    closed_once(&run, "limit");
}

#[test]
fn a_live_file_closes_once_when_its_task_is_cancelled() {
    let run = lifetime(
        "cancel",
        include_str!(
            "fixtures/embedded/programs/host_files/a_live_file_closes_once_when_its_task_is_cancelled-01.wzi"
        ),
        ExecutionProfile::default(),
        true,
    );
    assert!(
        run.failure
            .as_deref()
            .is_some_and(|failure| failure.contains("sibling failed"))
    );
    closed_once(&run, "cancel");
}

const SIMULATED: &str = include_str!("fixtures/embedded/programs/host_files/simulated-01.wzi");

fn simulated(tier: &str) -> SimulationDriver {
    let world = wizc::vm::fault_matrix::SimulationWorld::from_json(
        r#"{"directories":["/work","/work/real"],"files":{"/work/real/inner.txt":"inner","/outside":"x"},
            "links":{"/work/link":"real","/work/escape":"../outside"},"roots":["/work"]}"#,
    )
    .unwrap();
    let (modules, checked) = checked(SIMULATED);
    let units = units(&modules);
    let launch = Launch::unflagged(&checked);
    let mut driver = world.driver(3, ExecutionProfile::default());
    driver.strategy = ScheduleStrategy::Fifo;
    let outcome = match tier {
        "tree" => interp::run_main_with_driver(&checked, &units, &launch, &mut driver),
        "vm" => vm::run_main_with_driver(&checked, &units, &launch, &mut driver),
        _ => {
            let program = vm::compile(&checked, &units).expect("an executable program");
            let native = wizc::native::NativeProgram::compile(&program).expect("a native program");
            vm::run_main_on(
                &checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                Some(vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            )
        }
    };
    assert_eq!(outcome.failure, None, "{tier}");
    driver
}

#[test]
fn the_simulated_host_gives_the_same_answers_on_every_tier_and_a_byte_equal_trace() {
    let walked = simulated("tree");
    assert_eq!(
        walked.stdout,
        "3 2
inner
denied HostEnforcement
"
    );
    for tier in ["vm", "native"] {
        let other = simulated(tier);
        assert_eq!(walked.stdout, other.stdout, "{tier}");
        assert_eq!(walked.effect_trace(), other.effect_trace(), "{tier}");
        assert_eq!(other.open_files(), 0, "{tier}");
    }
}

#[test]
fn a_file_larger_than_a_chunk_is_transformed_exactly_in_fixed_chunks() {
    const PROGRAM: &str = include_str!("../../../evals/large-file/main.wzi");
    let root = scratch("large");
    let data: Vec<u8> = (0..3 * 65_536 + 123)
        .map(|index| (index * 7 % 251) as u8)
        .collect();
    std::fs::write(root.join("input.bin"), &data).unwrap();
    let shifted: Vec<u8> = data.iter().map(|byte| byte.wrapping_add(13)).collect();
    let hash = shifted.iter().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    });
    {
        let use_vm = true;
        let _ = std::fs::remove_file(root.join("output.bin"));
        let args = vec!["main.wzi".to_string(), text(&root)];
        let run = host_with(PROGRAM, use_vm, ExecutionProfile::default(), args);
        assert_eq!(run.failure, None);
        assert_eq!(
            run.stdout,
            format!(
                "{} bytes, fnv1a {hash}
",
                data.len()
            )
        );
        assert_eq!((run.closes, run.open), (2, 0));
        assert_eq!(std::fs::read(root.join("output.bin")).unwrap(), shifted);
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_symlink_leaving_the_directory_is_denied_by_the_host_before_its_target_is_read() {
    const PROGRAM: &str = include_str!("fixtures/embedded/programs/host_files/program-01.wzi");
    let root = scratch("symlink");
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("data/ok.txt"), "ok").unwrap();
    std::fs::write(root.join("secret.txt"), "S3CRET").unwrap();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink("../secret.txt", root.join("data/out"));
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(r"..\secret.txt", root.join("data/out"));
    if let Err(error) = linked {
        eprintln!("skipped: this host cannot create a symlink here: {error}");
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let source = PROGRAM.replace("ROOT", &text(&root));
    for use_vm in [false, true] {
        let run = host(&source, use_vm, ExecutionProfile::default());
        assert_eq!(run.failure, None);
        assert_eq!(
            run.stdout,
            "read ok
denied HostEnforcement
denied HostEnforcement
"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}
