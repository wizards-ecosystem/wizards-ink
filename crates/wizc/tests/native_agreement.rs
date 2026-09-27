//! The native tier gives the VM's answer or refuses: for fixed fixtures of the
//! shapes that once diverged, and for every program of the corpus.
#![cfg(not(target_family = "wasm"))]

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use wizc::authority::Launch;
use wizc::check::Checked;
use wizc::execution::ExecutionProfile;
use wizc::interp::{self, ModuleUnit, RunOutcome};
use wizc::native::NativeProgram;
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};
use wizc::vm::{self, NativeTier, Program};

/// What one launch of `main` shows its host: the simulation driver's
/// arguments, files, environment, clock, input and entropy are fixed data and
/// it schedules first in, first out, so a run is deterministic.
#[derive(Debug, PartialEq)]
struct Observed {
    stdout: String,
    stderr: String,
    outcome: Result<RunOutcome, String>,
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

    /// Launches `main` through the one launcher, on the VM or natively. A host
    /// panic is recorded as its message, so it never counts as agreement.
    fn run(&self, native: Option<&NativeProgram>) -> Observed {
        let units = self.units();
        let launch = Launch::unflagged(&self.checked);
        let mut driver = SimulationDriver::new(interp::eval::TEST_SEED);
        driver.strategy = ScheduleStrategy::Fifo;
        let tier = native.map(|native| NativeTier {
            program: &self.program,
            native,
        });
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            vm::run_main_on(
                &self.checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                tier,
            )
        }))
        .map_err(|panic| {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default();
            format!("host panic: {message}")
        });
        Observed {
            stdout: driver.stdout.clone(),
            stderr: driver.stderr.clone(),
            outcome,
        }
    }
}

/// Why a source is not a program; a program is a source with no syntax
/// diagnostics that checks without errors and compiles to WIR-M.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Skip {
    Syntax,
    Check,
    /// It imports modules no assignment of its group's other sources checks with.
    Group,
    Lowering,
}

fn compile(modules: Vec<ModuleData>, entry: usize) -> Result<Compiled, Skip> {
    if modules
        .iter()
        .any(|module| !module.syntax_diagnostics().is_empty())
    {
        return Err(Skip::Syntax);
    }
    let checked = project::check_modules(&modules, entry).map_err(|_| Skip::Check)?;
    if checked.has_errors() {
        return Err(Skip::Check);
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).map_err(|_| Skip::Lowering)?;
    drop(units);
    Ok(Compiled {
        modules,
        checked,
        program,
    })
}

/// Compiles `main` with the named modules beside it, as the fixture tests
/// load a module group.
fn compile_group(main: &str, modules: &[(&str, &str)]) -> Result<Compiled, Skip> {
    let mut analyzed = vec![
        project::analyze_source("main", "main.wzi", main.to_string()).map_err(|_| Skip::Syntax)?,
    ];
    for (name, source) in modules {
        analyzed.push(
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string())
                .map_err(|_| Skip::Syntax)?,
        );
    }
    compile(project::with_prelude(analyzed).map_err(|_| Skip::Check)?, 0)
}

/// Runs a fixture on the VM and natively, requires a native region in
/// `native_body`, equal observations, and the VM's known answer.
fn agree(source: &'static str, native_body: &'static str, expected: &str) {
    agree_group(source, &[], native_body, expected);
}

fn agree_group(
    main: &'static str,
    modules: &'static [(&'static str, &'static str)],
    native_body: &'static str,
    expected: &str,
) {
    let (vm, native) = std::thread::spawn(move || {
        let compiled = compile_group(main, modules).expect("the fixture is a program");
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
        (compiled.run(None), compiled.run(Some(&native)))
    })
    .join()
    .expect("the fixture runs");
    assert_eq!(native, vm);
    let outcome = vm.outcome.expect("the VM does not panic the host");
    assert_eq!((outcome.code, outcome.failure), (0, None));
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

#[test]
fn a_nested_constructor_compiles_natively_like_the_vm() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_nested_constructor_compiles_natively_like_the_vm-01.wzi"
        ),
        "build",
        "10\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_nested_constructor_compiles_natively_like_the_vm-02.wzi"
        ),
        "nest",
        "10\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_nested_constructor_compiles_natively_like_the_vm-03.wzi"
        ),
        "main",
        "20\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_nested_constructor_compiles_natively_like_the_vm-04.wzi"
        ),
        "main",
        "30\n",
    );
}

#[test]
fn a_fused_struct_projection_keeps_its_shuffle() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_fused_struct_projection_keeps_its_shuffle-01.wzi"
        ),
        "second",
        "66 5 22\n",
    );
}

/// The corpus, analyzed once per test binary and shared by both corpus tests.
struct Corpus {
    sources: usize,
    skipped: BTreeMap<Skip, Vec<String>>,
    programs: Vec<(String, Compiled)>,
}

/// The modules a source imports other than `std`'s: `import lexer.Token as
/// Token` imports `lexer`.
fn imported_modules(source: &str) -> Vec<&str> {
    let mut names: Vec<_> = source
        .lines()
        .filter_map(|line| line.strip_prefix("import "))
        .filter_map(|path| path.split([' ', '.']).next())
        .filter(|name| *name != "std")
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Every ordered choice of `count` distinct indices below `len`.
fn assignments(len: usize, count: usize) -> Vec<Vec<usize>> {
    if count == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for partial in assignments(len, count - 1) {
        for next in (0..len).filter(|index| !partial.contains(index)) {
            let mut extended = partial.clone();
            extended.push(next);
            all.push(extended);
        }
    }
    all
}

/// A fixture group is the files of one directory whose names differ only in
/// their `-NN` suffix. A source that imports modules other than `std`'s is
/// compiled as `main` with other files of its group as those modules, the
/// first assignment (in name and file order) that checks, as the fixture's own
/// test loads the group; a source with no such assignment is not a program.
fn corpus_programs() -> &'static Mutex<Corpus> {
    static CORPUS: OnceLock<Mutex<Corpus>> = OnceLock::new();
    CORPUS.get_or_init(|| Mutex::new(load_corpus()))
}

fn load_corpus() -> Corpus {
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

    fn group_of(path: &Path) -> (PathBuf, String) {
        let stem = path
            .file_stem()
            .expect("a source file name")
            .to_string_lossy()
            .to_string();
        let group = match stem.rsplit_once('-') {
            Some((group, number)) if number.chars().all(|c| c.is_ascii_digit()) => group,
            _ => &stem,
        };
        (
            path.parent().expect("a directory").to_path_buf(),
            group.to_string(),
        )
    }

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for root in [
        "crates/wizc/tests/fixtures/embedded/programs",
        "examples/v0.1",
        "examples/v0.2",
        "examples/v0.3",
        "examples/site",
        "benchmarks/memory",
    ] {
        wzi_files(&repo.join(root), &mut files);
    }
    let sources: Vec<_> = files
        .iter()
        .map(|path| {
            let label = path
                .strip_prefix(&repo)
                .unwrap_or(path)
                .display()
                .to_string()
                .replace('\\', "/");
            let text = std::fs::read_to_string(path).expect("readable source");
            (label, group_of(path), text)
        })
        .collect();
    let mut corpus = Corpus {
        sources: sources.len() + 1,
        skipped: BTreeMap::new(),
        programs: Vec::new(),
    };
    for (label, group, text) in &sources {
        let imports = imported_modules(text);
        let result = if imports.is_empty() {
            compile_group(text, &[]).map(|compiled| (label.clone(), compiled))
        } else {
            let siblings: Vec<_> = sources
                .iter()
                .filter(|(other, other_group, _)| other_group == group && other != label)
                .collect();
            assignments(siblings.len(), imports.len())
                .into_iter()
                .find_map(|choice| {
                    let modules: Vec<_> = imports
                        .iter()
                        .zip(&choice)
                        .map(|(name, sibling)| (*name, siblings[*sibling].2.as_str()))
                        .collect();
                    let named = imports
                        .iter()
                        .zip(&choice)
                        .map(|(name, sibling)| format!("{name}={}", siblings[*sibling].0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    compile_group(text, &modules)
                        .ok()
                        .map(|compiled| (format!("{label} with {named}"), compiled))
                })
                .ok_or(Skip::Group)
        };
        match result {
            Ok(program) => corpus.programs.push(program),
            Err(skip) => corpus.skipped.entry(skip).or_default().push(label.clone()),
        }
    }
    let (modules, entry) =
        project::load_project(&repo.join("generated/selfhost")).expect("the rehearsal loads");
    match compile(modules, entry) {
        Ok(compiled) => corpus
            .programs
            .push(("generated/selfhost".to_string(), compiled)),
        Err(skip) => corpus
            .skipped
            .entry(skip)
            .or_default()
            .push("generated/selfhost".to_string()),
    }
    corpus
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
    on_a_large_stack(corpus_compiles_natively);
}

fn corpus_compiles_natively() {
    let (sources, programs, grouped, skipped, failures) = {
        let corpus = corpus_programs().lock().expect("the corpus");
        let failures: Vec<_> = corpus
            .programs
            .iter()
            .filter_map(|(label, compiled)| {
                lower(label, &compiled.program)
                    .err()
                    .map(|error| format!("{label}: {error}"))
            })
            .collect();
        let grouped = corpus
            .programs
            .iter()
            .filter(|(label, _)| label.contains(" with "))
            .count();
        let skipped = corpus
            .skipped
            .iter()
            .map(|(skip, labels)| format!("{skip:?} {}", labels.len()))
            .collect::<Vec<_>>()
            .join(", ");
        for label in corpus.skipped.get(&Skip::Group).into_iter().flatten() {
            println!("group without a checking assignment: {label}");
        }
        (
            corpus.sources,
            corpus.programs.len(),
            grouped,
            skipped,
            failures,
        )
    };
    println!("{sources} sources; {programs} programs, {grouped} as module groups; not: {skipped}");
    assert!(
        failures.is_empty(),
        "{}",
        failures.join(
            "
"
        )
    );
    assert!(programs >= 631, "only {programs} programs compiled");
}

#[test]
fn every_corpus_program_runs_natively_like_the_vm() {
    on_a_large_stack(corpus_runs_natively_like_the_vm);
}

fn corpus_runs_natively_like_the_vm() {
    let mut ran = 0;
    let mut without_main = 0;
    let mut divergences = Vec::new();
    {
        let corpus = corpus_programs().lock().expect("the corpus");
        for (label, compiled) in &corpus.programs {
            if compiled.checked.main_entry().is_none() {
                without_main += 1;
                continue;
            }
            let Ok(native) = lower(label, &compiled.program) else {
                continue;
            };
            ran += 1;
            let vm = compiled.run(None);
            let native = compiled.run(Some(&native));
            if native != vm || vm.outcome.is_err() {
                divergences.push(format!(
                    "{label}:
  vm:     {vm:?}
  native: {native:?}"
                ));
            }
        }
    }
    println!("{ran} programs ran on both tiers, {without_main} have no main");
    assert!(
        divergences.is_empty(),
        "{}",
        divergences.join(
            "
"
        )
    );
    assert!(ran >= 457, "only {ran} programs ran");
}
