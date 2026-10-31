//! The native tier gives the VM's answer or refuses: for fixed fixtures of the
//! shapes that once diverged, and for every program of the corpus.
#![cfg(not(target_family = "wasm"))]

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use wizc::authority::Launch;
use wizc::check::Checked;
use wizc::execution::ExecutionProfile;
use wizc::interp::{self, ModuleUnit, RunOutcome};
use wizc::native::{NativeProgram, NativeTransitions};
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};
use wizc::vm::{self, NativeTier, Program};

/// What one launch of `main` shows its host: the simulation driver's
/// arguments, files, environment, clock, input and entropy are fixed data and
/// it schedules first in, first out, so a run is deterministic.
#[derive(PartialEq, Eq, Debug)]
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
        self.run_with_profile(native, ExecutionProfile::default())
    }

    fn run_with_profile(
        &self,
        native: Option<&NativeProgram>,
        profile: ExecutionProfile,
    ) -> Observed {
        let units = self.units();
        let launch = Launch::unflagged(&self.checked);
        let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
        driver.strategy = ScheduleStrategy::Fifo;
        let tier = native.map(|native| NativeTier {
            program: &self.program,
            native,
        });
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            vm::run_main_on(&self.checked, &units, &launch, &mut driver, profile, tier)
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
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Skip {
    Syntax,
    Check,
    /// It imports modules no assignment of its group's other sources checks with.
    Group,
    Lowering,
}

/// What a corpus program is made of, as plain data both corpus tests share.
enum Parts {
    Modules {
        main: String,
        modules: Vec<(String, String)>,
    },
    Project(PathBuf),
}

impl Parts {
    fn compile(&self) -> Result<Compiled, Skip> {
        match self {
            Self::Modules { main, modules } => {
                let modules: Vec<_> = modules
                    .iter()
                    .map(|(name, source)| (name.as_str(), source.as_str()))
                    .collect();
                compile_group(main, &modules)
            }
            Self::Project(root) => {
                let (modules, entry) = project::load_project(root).map_err(|_| Skip::Check)?;
                compile(modules, entry)
            }
        }
    }
}

/// The corpus, selected once per test binary. Each test compiles the programs
/// it needs from their parts, so no lock is held across that work.
struct Corpus {
    sources: usize,
    skipped: BTreeMap<Skip, Vec<String>>,
    programs: Vec<(String, Parts)>,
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
/// `native_body`, equal observations, and the VM's known answer, and returns
/// the native run's transitions.
fn agree(source: &'static str, native_body: &'static str, expected: &str) -> NativeTransitions {
    agree_group(source, &[], native_body, expected)
}

fn agree_group(
    main: &'static str,
    modules: &'static [(&'static str, &'static str)],
    native_body: &'static str,
    expected: &str,
) -> NativeTransitions {
    let (vm, transitions) = observe_both(main, modules, native_body);
    let outcome = vm.outcome.expect("the VM does not panic the host");
    assert_eq!((outcome.code, outcome.failure), (0, None));
    assert_eq!(vm.stdout, expected);
    transitions
}

/// [`agree`] for a program whose run fails: both tiers print `expected` and
/// fail with a message that starts with `failure`.
fn agree_failing(
    source: &'static str,
    native_body: &'static str,
    expected: &str,
    failure: &str,
) -> NativeTransitions {
    let (vm, transitions) = observe_both(source, &[], native_body);
    let outcome = vm.outcome.expect("the VM does not panic the host");
    let message = outcome.failure.expect("the run fails");
    assert!(message.starts_with(failure), "{message}");
    assert_eq!(vm.stdout, expected);
    transitions
}

/// The VM's observation, once the native run has observed the same, and the
/// native run's transitions.
fn observe_both(
    main: &'static str,
    modules: &'static [(&'static str, &'static str)],
    native_body: &'static str,
) -> (Observed, NativeTransitions) {
    let (vm, native, transitions) = std::thread::spawn(move || {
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
        let vm = compiled.run(None);
        wizc::native::reset_transitions();
        let native = compiled.run(Some(&native));
        (vm, native, wizc::native::transitions())
    })
    .join()
    .expect("the fixture runs");
    assert_eq!(native, vm);
    (vm, transitions)
}

fn corpus() -> &'static Corpus {
    static CORPUS: OnceLock<Corpus> = OnceLock::new();
    CORPUS.get_or_init(load_corpus)
}

fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// The modules a source imports other than `std`'s, each with the names it
/// takes from that module: `import lexer.Token` and `lexer.next(...)`
/// take `Token` and `next` from `lexer`.
fn imported_modules(source: &str) -> Vec<(&str, Vec<&str>)> {
    let mut names: Vec<_> = source
        .lines()
        .filter_map(|line| line.strip_prefix("import "))
        .filter_map(|path| path.split([' ', '.']).next())
        .filter(|name| *name != "std")
        .collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .map(|module| {
            let mut members = Vec::new();
            for (at, _) in source.match_indices(&format!("{module}.")) {
                let before = source[..at].chars().next_back();
                if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
                    continue;
                }
                if let Some(member) = identifiers(&source[at + module.len() + 1..]).next() {
                    members.push(member);
                }
            }
            members.sort_unstable();
            members.dedup();
            (module, members)
        })
        .collect()
}

/// Whether a source declares `name` as a function, type, trait, constant or
/// module value.
fn declares(source: &str, name: &str) -> bool {
    let words: Vec<_> = identifiers(source).collect();
    words.windows(2).any(|pair| {
        pair[1] == name
            && matches!(
                pair[0],
                "fn" | "struct"
                    | "enum"
                    | "trait"
                    | "const"
                    | "type"
                    | "effect"
                    | "resource"
                    | "let"
            )
    })
}

/// Every choice of one candidate per module, distinct, in candidate order.
fn assignments(candidates: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut all: Vec<Vec<usize>> = vec![Vec::new()];
    for options in candidates {
        let mut next = Vec::new();
        for partial in &all {
            for option in options.iter().filter(|option| !partial.contains(option)) {
                let mut extended = partial.clone();
                extended.push(*option);
                next.push(extended);
            }
        }
        all = next;
    }
    all
}

/// A source that imports modules other than `std`'s is compiled as `main`
/// with other files of its directory as those modules: for each module, the
/// files that declare every name the source takes from it, those of its own
/// fixture group (the same name up to the `-NN` suffix) first. The first
/// assignment that checks is the program, as the fixture's own test loads it;
/// a source with none is not a program.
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
    for (index, (label, group, text)) in sources.iter().enumerate() {
        let imports = imported_modules(text);
        let selected = if imports.is_empty() {
            compile_group(text, &[]).map(|_| {
                (
                    label.clone(),
                    Parts::Modules {
                        main: text.clone(),
                        modules: Vec::new(),
                    },
                )
            })
        } else {
            let mut directory: Vec<_> = (0..sources.len())
                .filter(|other| *other != index && sources[*other].1.0 == group.0)
                .collect();
            directory.sort_by_key(|other| sources[*other].1.1 != group.1);
            let candidates: Vec<Vec<usize>> = imports
                .iter()
                .map(|(_, members)| {
                    directory
                        .iter()
                        .copied()
                        .filter(|other| {
                            members
                                .iter()
                                .all(|member| declares(&sources[*other].2, member))
                        })
                        .collect()
                })
                .collect();
            assignments(&candidates)
                .into_iter()
                .find_map(|choice| {
                    let modules: Vec<_> = imports
                        .iter()
                        .zip(&choice)
                        .map(|((name, _), other)| (*name, sources[*other].2.as_str()))
                        .collect();
                    compile_group(text, &modules).ok()?;
                    let named = imports
                        .iter()
                        .zip(&choice)
                        .map(|((name, _), other)| format!("{name}={}", sources[*other].0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let modules = modules
                        .into_iter()
                        .map(|(name, source)| (name.to_string(), source.to_string()))
                        .collect();
                    Some((
                        format!("{label} with {named}"),
                        Parts::Modules {
                            main: text.clone(),
                            modules,
                        },
                    ))
                })
                .ok_or(Skip::Group)
        };
        match selected {
            Ok(program) => corpus.programs.push(program),
            Err(skip) => corpus.skipped.entry(skip).or_default().push(label.clone()),
        }
    }
    let selfhost = repo.join("generated/selfhost");
    match Parts::Project(selfhost.clone()).compile() {
        Ok(_) => corpus
            .programs
            .push(("generated/selfhost".to_string(), Parts::Project(selfhost))),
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

fn corpus_compiles_natively() {
    let corpus = corpus();
    let mut failures = Vec::new();
    for (label, parts) in &corpus.programs {
        let compiled = parts.compile().expect("a selected program compiles");
        if let Err(error) = lower(label, &compiled.program) {
            failures.push(format!("{label}: {error}"));
        }
    }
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
        println!("imports no assignment of its directory checks with: {label}");
    }
    let programs = corpus.programs.len();
    println!(
        "{} sources; {programs} programs, {grouped} as module groups; not: {skipped}",
        corpus.sources
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(programs >= 632, "only {programs} programs compiled");
}

fn corpus_runs_natively_like_the_vm() {
    let mut ran = 0;
    let mut without_main = 0;
    let mut divergences = Vec::new();
    for (label, parts) in &corpus().programs {
        let compiled = parts.compile().expect("a selected program compiles");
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
            divergences.push(format!("{label}:\n  vm:     {vm:?}\n  native: {native:?}"));
        }
    }
    println!("{ran} programs ran on both tiers, {without_main} have no main");
    assert!(divergences.is_empty(), "{}", divergences.join("\n"));
    assert!(ran >= 458, "only {ran} programs ran");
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
fn an_ordering_chain_runs_natively_like_the_vm() {
    let source = include_str!(
        "fixtures/embedded/programs/native_agreement/an_ordering_chain_runs_natively_like_the_vm-01.wzi"
    );
    for body in ["count_inside", "between"] {
        agree(source, body, "401\ntrue false false\n");
    }
}

#[test]
fn conditional_patterns_run_natively_like_the_vm() {
    let source = include_str!(
        "fixtures/embedded/programs/native_agreement/conditional_patterns_run_natively_like_the_vm-01.wzi"
    );
    for body in ["halvings", "odd_part"] {
        agree(source, body, "3 0 6\n5 7 0\n");
    }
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
fn two_phase_arguments_read_the_place_natively() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/two_phase_arguments_read_the_place_natively-01.wzi"
        ),
        "fill",
        "[6, 2, 2, 4]\n",
    );
}

/// A panic in an argument of a call in a native body, and a cancellation that
/// reaches a suspended native loop inside an argument, both arrive before
/// exclusive access begins: the frame that holds the ledger closes it without
/// the call's write.
#[test]
fn a_failure_during_argument_evaluation_writes_nothing_back_natively() {
    let panicked = agree_failing(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_failure_during_argument_evaluation_writes_nothing_back_natively-01.wzi"
        ),
        "fill",
        "closed audit [1, 2, 2]\n",
        "panic: stop",
    );
    let cancelled = agree_failing(
        include_str!(
            "fixtures/embedded/programs/concurrency/cancellation_during_argument_evaluation_writes_nothing_back-01.wzi"
        ),
        "forever",
        "closed task [1]\n",
        "panic: stop",
    );
    assert!(panicked.region_starts > 0, "{panicked:?}");
    assert!(
        cancelled.region_starts > 0 && cancelled.yields > 0,
        "{cancelled:?}"
    );
}

#[test]
fn read_default_ownership_survives_native_calls_and_abnormal_exits() {
    for (source, expected, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-01.wzi"
            ),
            "supplied 1\nclosed default second\nclosed default first\ndefault 2\ndone\nclosed supplied\n",
            None,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-02.wzi"
            ),
            "inspecting 2\nclosed default second\nclosed default first\nclosed held\n",
            Some("callee failed"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-03.wzi"
            ),
            "closed default second\nclosed default first\nclosed held\n",
            Some("division by zero"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-04.wzi"
            ),
            "inspecting 2 with 1 default and 1 supplied\nclosing default second\nclosing default first\nclosed earlier default\nclosed supplied temporary\nclosed returned\nclosed held\n",
            Some("default cleanup failed"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/cancellation_closes_a_parked_read_default-01.wzi"
            ),
            "closed default second\nclosed default first\n",
            Some("child failed"),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/resources/a_dictionary_reuses_a_resource_argument_register-01.wzi"
            ),
            "a 2\nb 3\na 1003\nb 12\na 4\nb 6\nclosed o\na 1\nb Err(Wrapped(\"w\"))\nclosed p\na 1\n\
             b 3\nclosed q\na 1\nb    8\na 1\nb 5 7\na held\nb 3\nclosed held\na 3\nb 3\na 1\n\
             b <Pair(a: 1, b: 2)> 3 [9]\n",
            None,
        ),
    ] {
        let source = format!(
            "{}{source}",
            include_str!("fixtures/embedded/programs/resources/module-01.wzi")
        );
        let compiled = compile_group(&source, &[]).expect("the fixture is a program");
        let native = NativeProgram::compile(&compiled.program).expect("the fixture lowers");
        let vm = compiled.run(None);
        wizc::native::reset_transitions();
        let native = compiled.run(Some(&native));
        assert!(wizc::native::transitions().region_starts > 0);
        assert_eq!(native, vm);
        assert_eq!(native.stdout, expected);
        let outcome = native
            .outcome
            .expect("the native tier does not panic the host");
        if let Some(failure) = failure {
            assert!(outcome.failure.is_some_and(|found| found.contains(failure)));
        } else {
            assert_eq!((outcome.code, outcome.failure), (0, None));
        }
    }
    let source = format!(
        "{}{}",
        include_str!("fixtures/embedded/programs/resources/module-01.wzi"),
        include_str!(
            "fixtures/embedded/programs/resources/a_read_default_stays_owned_by_the_call-05.wzi"
        ),
    );
    let compiled = compile_group(&source, &[]).expect("the fixture is a program");
    let native = NativeProgram::compile(&compiled.program).expect("the fixture lowers");
    let down = compiled
        .program
        .bodies()
        .iter()
        .position(|body| body.name == "down")
        .map(|index| vm::code::BodyId(index as u32))
        .expect("the recursive helper exists");
    let body = compiled.program.body(down);
    let call_pc = body
        .code
        .iter()
        .position(|op| {
            matches!(op, vm::code::Op::Call(_, vm::code::Callee::Fn(function), _, _, 0)
                if compiled.program.fn_body(*function) == Some(down))
        })
        .expect("the helper calls itself");
    assert!(native.supports_region(down, 0));
    assert!(native.supports_region(down, call_pc));
    let vm = compiled.run(None);
    wizc::native::reset_transitions();
    let completed = compiled.run(Some(&native));
    assert!(wizc::native::transitions().region_starts > 0);
    assert_eq!(completed, vm);
    assert_eq!(
        completed.stdout,
        "closed default second\nclosed default first\ncount 2\nclosed held\n",
    );
    let outcome = completed
        .outcome
        .expect("the native tier does not panic the host");
    assert_eq!((outcome.code, outcome.failure), (0, None));

    let profile = wizc::execution::ExecutionOptions { max_call_depth: 3 }
        .validate()
        .expect("the default-backed call and its first recursive helper enter");
    let vm = compiled.run_with_profile(None, profile);
    wizc::native::reset_transitions();
    let refused = compiled.run_with_profile(Some(&native), profile);
    let outcome = refused
        .outcome
        .as_ref()
        .expect("the native tier does not panic the host");
    assert!(outcome.configuration_error.is_none(), "{refused:?}");
    assert!(outcome.entry_error.is_none(), "{refused:?}");
    let transitions = wizc::native::transitions();
    assert!(transitions.region_starts > 0);
    assert_eq!(transitions.call_exits, 1);
    assert_eq!(refused, vm);
    assert_eq!(
        refused.stdout,
        "closed default second\nclosed default first\nclosed held\n",
    );
    let failure = refused
        .outcome
        .expect("the native tier does not panic the host")
        .failure_detail
        .expect("the recursive callee is refused");
    let wizc::execution::FailureCause::ResourceLimit(limit) = failure.cause else {
        panic!("unexpected failure: {failure:?}");
    };
    assert_eq!((limit.limit, limit.attempted), (3, 4));
    assert_eq!(
        limit.site,
        wizc::execution::FailureSite::Source {
            module: body.module,
            span: body.spans[call_pc],
        },
    );
    assert_eq!(
        limit.callee,
        wizc::execution::CallableIdentity {
            module: body.module,
            span: body.span,
            name: body.name.clone(),
        },
    );
}

#[test]
fn a_read_parameter_runs_natively_like_the_vm() {
    let source = include_str!(
        "fixtures/embedded/programs/native_agreement/a_read_parameter_runs_natively_like_the_vm-01.wzi"
    );
    let expected = "18 12 3 2\nclosed second\nclosed first\n";
    agree(source, "total", expected);
    agree(source, "weigh", expected);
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
fn a_direct_body_runs_every_instruction_a_struct_fusion_would_cover() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_direct_body_runs_every_instruction_a_struct_fusion_would_cover-01.wzi"
        ),
        "second",
        "66 5 22\n",
    );
}

/// `xs.len()` copies `xs` while the borrow that feeds `xs[...]` is live, and
/// the copy makes the list shared. Every register that can hold the list
/// reloads its tag after the copy, so the borrow and its owner stay paired when
/// native code leaves for the VM at `len`.
#[test]
fn a_copied_list_reloads_its_tag_after_clone_object() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_copied_list_reloads_its_tag_after_clone_object-01.wzi"
        ),
        "main",
        "358\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_copied_list_reloads_its_tag_after_clone_object-02.wzi"
        ),
        "main",
        "1306 1279 1210\n",
    );
}

/// Read loops over a list another binding shares agree on both tiers: one
/// copied with `let`, a parameter the callee stores as a shared copy, and two
/// parameters sharing one list, each loop with its own guard. Each list is built
/// natively; `memory.rs` counts that such a loop stays native.
#[test]
fn a_read_only_guard_accepts_a_shared_list() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_read_only_guard_accepts_a_shared_list-01.wzi"
        ),
        "main",
        "16274104 961\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_read_only_guard_accepts_a_shared_list-02.wzi"
        ),
        "weighted",
        "285000 17\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_read_only_guard_accepts_a_shared_list-03.wzi"
        ),
        "pairs",
        "450000 8\n",
    );
}

/// A read loop and a write loop over a list shorter than their index bound fail
/// their guards and agree on both tiers, the VM reading or writing with its own
/// checks; `memory.rs` counts that the VM keeps such a region for the rest of
/// the activation.
#[test]
fn a_failed_guard_stops_re_entry_for_the_activation() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_failed_guard_stops_re_entry_for_the_activation-01.wzi"
        ),
        "main",
        "350000\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_failed_guard_stops_re_entry_for_the_activation-02.wzi"
        ),
        "main",
        "99980000 100000004\n",
    );
}

/// A `match` passed as a call argument keeps its selected arm's value natively:
/// interpolated in `main` (`-01`), in a function (`-02`), twice in one
/// expression (`-03`), and bound by a `let` first (`-04`). Each body prints, so
/// the VM runs the match and native code starts at the call. The compiler
/// types the copy that passes the result by the match's unreachable last
/// write, `Unit`, so native code must take the argument's kind from the
/// writes that reach the call.
#[test]
fn a_match_passed_as_a_call_argument_keeps_its_arm() {
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-01.wzi"
        ),
        "main",
        "7\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-02.wzi"
        ),
        "show",
        "7\n5\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-03.wzi"
        ),
        "main",
        "7 8\n11\n",
    );
    agree(
        include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-04.wzi"
        ),
        "main",
        "3\n7\n5\n",
    );
}

/// A projected field is a tree only where the schema table says so. In `-01`
/// a box holds an `Int`, so the generic payload `measure` passes on is not
/// proven a tree, `weight` takes it with its tag, and the loop stays native:
/// with the payload taken for a tree, every call fell back to the VM. `-02`
/// passes both an `Int` and an `Option` payload the same way. In `-03`
/// `Node` holds an `Int` in field 0, the field of a `Some` payload, and the
/// recursion stays native; it would with every schema counted too, since a
/// tagged tree argument takes the guarded return inline, so
/// `a_match_arm_reads_the_schemas_of_its_variant` is the test of the match
/// arm's narrowing.
#[test]
fn a_tree_consumer_reads_field_kinds_from_the_schema() {
    for (fixture, body, expected, transitions) in [
        (
            include_str!(
                "fixtures/embedded/programs/native_agreement/a_tree_consumer_reads_field_kinds_from_the_schema-01.wzi"
            ),
            "measure",
            "2000\n",
            (0, 1, 0),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/native_agreement/a_tree_consumer_reads_field_kinds_from_the_schema-02.wzi"
            ),
            "measure",
            "4000\n",
            (0, 1, 0),
        ),
        (
            include_str!(
                "fixtures/embedded/programs/native_agreement/a_tree_consumer_reads_field_kinds_from_the_schema-03.wzi"
            ),
            "sum",
            "10040\n",
            (1, 1, 1),
        ),
    ] {
        let counted = agree(fixture, body, expected);
        assert_eq!(
            (counted.vm_fallbacks, counted.region_starts, counted.exports),
            transitions,
            "{counted:?}"
        );
    }
}

/// The launcher runs a native program only beside the program it was compiled
/// from. Both runs replay a recording of the VM's run, so the replay's report
/// of recorded events it never saw shows that the refused launch still
/// finished its driver.
#[test]
fn the_launcher_refuses_a_native_program_compiled_from_another_program() {
    std::thread::spawn(|| {
        let source = include_str!(
            "fixtures/embedded/programs/native_agreement/a_match_on_a_projected_field_takes_the_vm_arm-01.wzi"
        );
        let first = compile_group(source, &[]).expect("the fixture is a program");
        let second = compile_group(source, &[]).expect("the fixture is a program");
        let native = NativeProgram::compile(&second.program).expect("the fixture lowers");
        let launch = |compiled: &Compiled, driver: &mut SimulationDriver, tier| {
            let units = compiled.units();
            vm::run_main_on(
                &compiled.checked,
                &units,
                &Launch::unflagged(&compiled.checked),
                driver,
                ExecutionProfile::default(),
                tier,
            )
        };
        let mut recorder = SimulationDriver::new(interp::eval::TEST_SEED);
        let recorded = launch(&second, &mut recorder, None);
        assert_eq!((recorded.code, recorded.failure), (0, None));

        let mut matching = SimulationDriver::replay(recorder.recording());
        let ran = launch(
            &second,
            &mut matching,
            Some(NativeTier {
                program: &second.program,
                native: &native,
            }),
        );
        assert_eq!((ran.code, ran.failure), (0, None));
        assert_eq!(matching.stdout, "0\n");
        assert_eq!(matching.divergence(), None);

        let mut refused = SimulationDriver::replay(recorder.recording());
        let outcome = launch(
            &first,
            &mut refused,
            Some(NativeTier {
                program: &first.program,
                native: &native,
            }),
        );
        assert_eq!(outcome.code, 1);
        assert!(
            outcome
                .failure
                .as_deref()
                .is_some_and(|failure| failure.starts_with("error:")),
            "{outcome:?}"
        );
        assert_eq!(refused.stdout, "");
        assert!(
            refused
                .divergence()
                .is_some_and(|divergence| divergence.starts_with("effect replay ended at event 0")),
            "{:?}",
            refused.divergence()
        );
    })
    .join()
    .expect("the launches complete");
}

/// A refusal is an instruction or body left to the VM, which compilation
/// reports as success; any error is a lowering or verifier failure.
#[test]
fn every_corpus_program_compiles_natively() {
    on_a_large_stack(corpus_compiles_natively);
}

/// A host panic on the VM is a failure too, so a crash never counts as agreement.
#[test]
fn every_corpus_program_runs_natively_like_the_vm() {
    on_a_large_stack(corpus_runs_natively_like_the_vm);
}

/// A generic function's Copy body runs on a direct call with `Copy` type arguments,
/// and so do the defaults, closures and tasks it reaches; the native tier honours
/// the same choice and gives the VM's answer, on ordinary and failing exits.
#[test]
fn copy_calls_agree_with_the_native_tier() {
    let ledger = include_str!("fixtures/embedded/programs/resources/module-01.wzi");
    let template = include_str!(
        "fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-01.wzi"
    );
    let paths = include_str!(
        "fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-02.wzi"
    );
    let tasks = include_str!(
        "fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-03.wzi"
    );
    let conversions = include_str!(
        "fixtures/embedded/templates/resources/copy_instantiations_share_their_list_through_generic_calls-04.wzi"
    );
    for (source, expected, failure) in [
        (
            format!(
                "{ledger}{}",
                include_str!(
                    "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-01.wzi"
                )
            ),
            "names 3 3 b\nclosed second\nclosed first\nledgers 2\nrelayed 1\nclosed right\n\
             closed left\nwindow 1\nclosed wrapped\nclosure 1\nclosed middle\nclosed relayed\n",
            None,
        ),
        (
            format!(
                "{ledger}{}",
                include_str!(
                    "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-02.wzi"
                )
            ),
            "names 2\nclosed second\nclosed first\nclosed held\n",
            Some("too many"),
        ),
        (
            format!(
                "{ledger}{}",
                include_str!(
                    "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-03.wzi"
                )
            ),
            "closed held\n",
            Some("too many"),
        ),
        (template.replace("COUNT", "64"), "4160\n", None),
        (paths.replace("COUNT", "64"), "64\n", None),
        (conversions.replace("COUNT", "64"), "64\n", None),
        (tasks.replace("COUNT", "64"), "64\n", None),
        (
            format!(
                "{ledger}{}",
                include_str!(
                    "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-06.wzi"
                )
            ),
            "names 1 2 3\nclosed second\nclosed first\nledgers 1\nclosed extra\nclosed kept\n\
             padded 2\nclosed alone\ndefaulted 1\n",
            None,
        ),
        (
            format!(
                "{ledger}{}",
                include_str!(
                    "fixtures/embedded/programs/resources/generic_calls_close_resource_lists_once-08.wzi"
                )
            ),
            "names 1\nclosed second\nclosed first\nclosed held\n",
            Some("too many"),
        ),
    ] {
        let compiled = compile_group(&source, &[]).expect("the fixture is a program");
        assert!(
            compiled
                .program
                .bodies()
                .iter()
                .any(|body| !body.copy_calls.is_empty())
        );
        let native = NativeProgram::compile(&compiled.program).expect("the fixture lowers");
        let vm = compiled.run(None);
        wizc::native::reset_transitions();
        let native = compiled.run(Some(&native));
        assert!(wizc::native::transitions().region_starts > 0);
        assert_eq!(native, vm);
        assert_eq!(native.stdout, expected);
        let outcome = native
            .outcome
            .expect("the native tier does not panic the host");
        match failure {
            Some(failure) => assert!(outcome.failure.is_some_and(|found| found.contains(failure))),
            None => assert_eq!((outcome.code, outcome.failure), (0, None)),
        }
    }
}
