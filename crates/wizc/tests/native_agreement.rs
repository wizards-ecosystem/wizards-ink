//! The native tier gives the VM's answer or refuses: for fixed fixtures of the
//! shapes that once diverged, and for every program of the corpus.
#![cfg(not(target_family = "wasm"))]

use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use wizc::check::{Checked, MainAbi};
use wizc::execution::{ConfigurationError, ExecutionProfile};
use wizc::interp::{self, ModuleUnit};
use wizc::native::NativeProgram;
use wizc::project::{self, ModuleData};
use wizc::runtime::{EffectEvent, RuntimeDriver, SimulationDriver};
use wizc::vm::{self, Program};

/// The simulation driver's host, whose arguments, files, environment, clock,
/// input and entropy are fixed data, scheduled first in, first out as the
/// production driver schedules. The simulation's own scheduler explores
/// interleavings at a cost linear in the runnable tasks per decision, which a
/// workload of 100,000 tasks cannot afford.
struct FixedHost(SimulationDriver);

impl RuntimeDriver for FixedHost {
    fn begin_execution(&mut self, profile: ExecutionProfile) -> Result<(), ConfigurationError> {
        self.0.begin_execution(profile)
    }
    fn stdout(&mut self, text: &str) -> io::Result<()> {
        self.0.stdout(text)
    }
    fn stderr(&mut self, text: &str) -> io::Result<()> {
        self.0.stderr(text)
    }
    fn read_line(&mut self) -> io::Result<Option<String>> {
        self.0.read_line()
    }
    fn args(&mut self) -> &[String] {
        self.0.args()
    }
    fn env_var(&mut self, name: &str) -> Option<String> {
        self.0.env_var(name)
    }
    fn fs_read_text(&mut self, path: &str) -> io::Result<String> {
        self.0.fs_read_text(path)
    }
    fn fs_write_text(&mut self, path: &str, text: &str) -> io::Result<()> {
        self.0.fs_write_text(path, text)
    }
    fn fs_exists(&mut self, path: &str) -> bool {
        self.0.fs_exists(path)
    }
    fn fs_list_dir(&mut self, path: &str) -> io::Result<Vec<String>> {
        self.0.fs_list_dir(path)
    }
    fn now_ms(&mut self) -> i64 {
        self.0.now_ms()
    }
    fn sleep_ms(&mut self, ms: u64) {
        self.0.sleep_ms(ms)
    }
    fn entropy(&mut self) -> u64 {
        self.0.entropy()
    }
    fn request_exit(&mut self, code: u8) {
        self.0.request_exit(code)
    }
    fn choose_task(&mut self, _: &[usize], _: u64) -> usize {
        0
    }
    fn choose_queued_task(&mut self, _: &VecDeque<usize>, _: u64) -> usize {
        0
    }
    fn effect_trace(&self) -> &[EffectEvent] {
        self.0.effect_trace()
    }
    fn requested_exits(&self) -> &[u8] {
        self.0.requested_exits()
    }
    fn finish(&mut self) {
        self.0.finish()
    }
}

/// What one run shows its host.
#[derive(Debug, PartialEq)]
struct Observed {
    stdout: String,
    stderr: String,
    failure: Option<String>,
}

struct Compiled {
    modules: Vec<ModuleData>,
    checked: Checked,
    program: Program,
}

impl Compiled {
    fn units(&self) -> Vec<ModuleUnit<'_>> {
        self.modules.iter().map(|module| module.unit()).collect()
    }

    /// `None` without an ambient `main`: a root-capability entry is launched
    /// by `vm::run_main_with_driver`, which has no native form.
    fn run(&self, native: Option<&NativeProgram>) -> Option<Observed> {
        let main = self.checked.main_entry()?;
        if main.abi != MainAbi::Ambient {
            return None;
        }
        let main = main.function;
        let units = self.units();
        let mut driver = FixedHost(SimulationDriver::new(interp::eval::TEST_SEED));
        let failure = catch_unwind(AssertUnwindSafe(|| {
            let machine = match native {
                Some(native) => {
                    vm::Vm::new_native(&self.program, &self.checked, &mut driver, native)
                }
                None => vm::Vm::new(&self.program, &self.checked, &mut driver),
            };
            match machine {
                Ok(mut machine) => machine
                    .call_named_fn(main)
                    .err()
                    .map(|panic| interp::render_panic(&panic, &units)),
                Err(error) => Some(format!("refused: {error}")),
            }
        }))
        .unwrap_or_else(|panic| {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default();
            Some(format!("host panic: {message}"))
        });
        Some(Observed {
            stdout: driver.0.stdout.clone(),
            stderr: driver.0.stderr.clone(),
            failure,
        })
    }
}

/// `None` for a source that is not a program: a syntax error, a check error or
/// a WIR-M refusal, as fixtures written to fail have.
fn compile(modules: Vec<ModuleData>, entry: usize) -> Option<Compiled> {
    if modules
        .iter()
        .any(|module| !module.syntax_diagnostics().is_empty())
    {
        return None;
    }
    let checked = project::check_modules(&modules, entry).ok()?;
    if checked.has_errors() {
        return None;
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).ok()?;
    drop(units);
    Some(Compiled {
        modules,
        checked,
        program,
    })
}

fn compile_source(source: String) -> Option<Compiled> {
    let module = project::analyze_source("main", "main.wzi", source).ok()?;
    compile(project::with_prelude(vec![module]).ok()?, 0)
}

/// Runs a fixture on the VM and natively, requires a native region in
/// `native_body`, equal observations, and the VM's known answer.
fn agree(source: &'static str, native_body: &'static str, expected: &str) {
    let (vm, native) = std::thread::spawn(move || {
        let compiled = compile_source(source.to_string()).expect("the fixture is a program");
        let native = NativeProgram::compile(&compiled.program).expect("the fixture lowers");
        let body = compiled
            .program
            .bodies()
            .iter()
            .position(|body| body.name == native_body)
            .map(|index| vm::code::BodyId(index as u32))
            .expect("the named body exists");
        assert!(
            (0..compiled.program.body(body).code.len()).any(|pc| native.supports_region(body, pc)),
            "{native_body} has no native region"
        );
        (
            compiled.run(None).expect("the fixture has a main"),
            compiled.run(Some(&native)).expect("the fixture has a main"),
        )
    })
    .join()
    .expect("the fixture runs");
    assert_eq!(native, vm);
    assert_eq!(vm.failure, None);
    assert_eq!(vm.stdout, expected);
}

#[test]
fn a_projected_option_field_compares_with_none_like_the_vm() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_option_field_compares_with_none_like_the_vm-01.wzi"
        ),
        "grow",
        "0 1\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_option_field_compares_with_none_like_the_vm-02.wzi"
        ),
        "grow",
        "0\nfalse true false\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_option_field_compares_with_none_like_the_vm-03.wzi"
        ),
        "main",
        "0\n0 1 0\n1 0\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_option_field_compares_with_none_like_the_vm-04.wzi"
        ),
        "check",
        "10 20\nfalse true\ntrue\nfalse\nfalse\n",
    );
}

#[test]
fn a_match_on_a_projected_field_takes_the_vm_arm() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_on_a_projected_field_takes_the_vm_arm-01.wzi"
        ),
        "main",
        "0\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_on_a_projected_field_takes_the_vm_arm-02.wzi"
        ),
        "main",
        "0\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_on_a_projected_field_takes_the_vm_arm-03.wzi"
        ),
        "main",
        "0 1 4 0\n",
    );
}

#[test]
fn a_projected_field_the_vm_consumes_keeps_its_representation() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_field_the_vm_consumes_keeps_its_representation-01.wzi"
        ),
        "probe",
        "21 12\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_field_the_vm_consumes_keeps_its_representation-02.wzi"
        ),
        "main",
        "has left 6 true\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_projected_field_the_vm_consumes_keeps_its_representation-03.wzi"
        ),
        "measure",
        "0 107 10\nitem 4\n10\nvalue 5\n",
    );
}

#[test]
fn a_variant_with_many_payload_schemas_projects_like_the_vm() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_variant_with_many_payload_schemas_projects_like_the_vm-01.wzi"
        ),
        "grow",
        "5 0 1\n",
    );
}

#[test]
fn a_pattern_payload_keeps_its_scalar_kind() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-01.wzi"
        ),
        "describe",
        "empty false circle 7 true rect 2 5 10 4 9\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-02.wzi"
        ),
        "area",
        "10 60 22\n4 9 true\n-1.5 0.0\n",
    );
}

#[test]
fn payload_schemas_that_differ_by_field_tag_stay_distinct() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/payload_schemas_that_differ_by_field_tag_stay_distinct-01.wzi"
        ),
        "main",
        "4 5\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/payload_schemas_that_differ_by_field_tag_stay_distinct-02.wzi"
        ),
        "main",
        "4 5 3\n",
    );
}

#[test]
fn a_direct_predicate_checks_the_tag_before_the_schema_table() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_direct_predicate_checks_the_tag_before_the_schema_table-01.wzi"
        ),
        "main",
        "0 1 15 true true true true\n1\n",
    );
}

/// Every source under these roots, and the rehearsal project.
fn corpus() -> Vec<(String, Option<Compiled>)> {
    fn wzi_files(path: &Path, files: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
            .map(|entry| entry.expect("corpus entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                wzi_files(&entry, files);
            } else if entry
                .extension()
                .is_some_and(|extension| extension == "wzi")
            {
                files.push(entry);
            }
        }
    }

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    for root in [
        "crates/wizc/tests/fixtures/embedded/programs",
        "examples/v0.1",
        "examples/v0.2",
        "examples/v0.3",
        "examples/site",
        "benchmarks/memory",
    ] {
        let mut files = Vec::new();
        wzi_files(&repo.join(root), &mut files);
        for path in files {
            let label = path
                .strip_prefix(&repo)
                .unwrap_or(&path)
                .display()
                .to_string()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("readable source");
            let compiled = compile_source(source);
            sources.push((label, compiled));
        }
    }
    let (modules, entry) =
        project::load_project(&repo.join("generated/selfhost")).expect("the rehearsal loads");
    sources.push(("generated/selfhost".to_string(), compile(modules, entry)));
    sources
}

fn on_a_large_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(work)
        .expect("corpus thread")
        .join()
        .expect("corpus thread completes")
}

fn lower(label: &str, program: &Program) -> Result<NativeProgram, String> {
    catch_unwind(AssertUnwindSafe(|| NativeProgram::compile(program)))
        .unwrap_or_else(|_| Err(format!("{label}: native compilation panicked")))
}

/// A refusal is an instruction or body left to the VM, which compilation
/// reports as success; any error is a lowering or verifier failure.
#[test]
fn every_corpus_program_compiles_natively() {
    let (programs, failures) = on_a_large_stack(|| {
        let mut programs = 0;
        let mut failures = Vec::new();
        for (label, compiled) in corpus() {
            let Some(compiled) = compiled else {
                continue;
            };
            programs += 1;
            if let Err(error) = lower(&label, &compiled.program) {
                failures.push(format!("{label}: {error}"));
            }
        }
        (programs, failures)
    });
    println!("{programs} programs compiled natively");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(programs >= 607, "only {programs} programs compiled");
}

/// A host panic on the VM is a failure too, so a crash never counts as agreement.
#[test]
fn every_corpus_program_runs_natively_like_the_vm() {
    let (ran, divergences) = on_a_large_stack(|| {
        let mut ran = 0;
        let mut divergences = Vec::new();
        for (label, compiled) in corpus() {
            let Some(compiled) = compiled else {
                continue;
            };
            let Ok(native) = lower(&label, &compiled.program) else {
                continue;
            };
            let Some(vm) = compiled.run(None) else {
                continue;
            };
            ran += 1;
            let native = compiled.run(Some(&native)).expect("the program has a main");
            if native != vm
                || vm
                    .failure
                    .as_deref()
                    .is_some_and(|failure| failure.starts_with("host panic"))
            {
                divergences.push(format!("{label}:\n  vm:     {vm:?}\n  native: {native:?}"));
            }
        }
        (ran, divergences)
    });
    println!("{ran} programs ran on both tiers");
    assert!(divergences.is_empty(), "{}", divergences.join("\n"));
    assert!(ran >= 429, "only {ran} programs ran");
}
