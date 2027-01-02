use std::io::Read;

use wizc::RootDatabase;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Diagnostic;
use wizc::level::Level;
use wizc::package::{self, Identity, Lock, LockSource, LockedPackage, Version};
use wizc::project::{self, ModuleData};
use wizc::syntax::tree::Child;
use wizexec::execution::ExecutionProfile;
use wizexec::interp::RunOutcome;
use wizexec::runtime::SimulationDriver;
use wizir::code::Program;

#[path = "../../crates/wizc/tests/support/image_source.rs"]
mod image_source;

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_INPUT_BYTES: u64 = 1024 * 1024;

/// The invariant the fuzz target `name` (a `[[bin]]` of this crate) holds every input to.
pub fn target(name: &str) -> Option<fn(&[u8])> {
    Some(match name {
        "lexer" => check_tokens,
        "parser" => check_tree,
        "formatter_idempotence" => check_formatting,
        "package_file_parser" => check_package_file,
        "package_resolver" => check_package_resolution,
        "wirm_image" => |data| {
            check_image(data);
        },
        "checker" => check_program,
        "portable_artifact" => check_portable_artifact,
        _ => return None,
    })
}

/// The entry point of every fuzz target: its invariant over standard input.
pub fn run(name: &str) {
    let check =
        target(name).unwrap_or_else(|| panic!("no invariant is written for fuzz target {name}"));
    check(&input());
}

/// The `wirm_image` seeds, made from the v0.1 examples by stage 0 or by the compiler `WIZZY_FRONTEND` selects,
/// by file name; the seed test replays them in memory and `examples/image_seeds.rs` writes them where a
/// campaign starts.
pub fn image_seeds() -> Vec<(String, Vec<u8>)> {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/v0.1");
    ["hello", "structs", "enums", "collections"]
        .into_iter()
        .map(|name| {
            let source = std::fs::read_to_string(examples.join(format!("{name}.wzi")))
                .expect("a v0.1 example");
            let image = image_of(source).unwrap_or_else(|error| panic!("{name}: {error}"));
            (format!("{name}.wzm"), image)
        })
        .collect()
}

/// The image the selected compiler makes of a one-module program.
pub fn image_of(source: String) -> Result<Vec<u8>, String> {
    if let Some(image) = image_source::of_source("main.wzi", &source) {
        return image;
    }
    let failed = |error: CompilerError| error.to_string();
    let module = project::analyze_source("main", "main.wzi", source).map_err(failed)?;
    let modules = project::with_prelude(vec![module]).map_err(failed)?;
    let checked = project::check_modules(&modules, 0).map_err(failed)?;
    if checked.has_errors() {
        return Err("the program does not check".to_string());
    }
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = wizc::vm::compile_mono(&checked, &units).map_err(|error| error.to_string())?;
    wizir::image::encode(&program).map_err(|error| error.to_string())
}

/// What a run of `main` shows: its output, its error output, how it failed and its exit code.
pub type Shown = (Vec<u8>, String, Option<String>, u8);

/// `main` run by one engine on the simulated host every engine gets.
pub fn shown(run: impl FnOnce(&mut SimulationDriver, ExecutionProfile) -> RunOutcome) -> Shown {
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(1, profile);
    let outcome = run(&mut driver, profile);
    (
        std::mem::take(&mut driver.stdout),
        std::mem::take(&mut driver.stderr),
        outcome.failure.or(outcome.entry_error),
        outcome.code,
    )
}

pub fn input() -> Vec<u8> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("read fuzz input");
    bytes
}

/// The compiler's answer, or none when it refused the input at one of its limits.
fn within_limits<T>(answer: Result<T, CompilerError>) -> Option<T> {
    match answer {
        Ok(answer) => Some(answer),
        Err(
            CompilerError::BudgetExceeded { .. }
            | CompilerError::MeterOverflow { .. }
            | CompilerError::AllocationFailed,
        ) => None,
        Err(error) => panic!("neither an answer nor a limit: {error}"),
    }
}

/// Lexing tiles the source with tokens on character boundaries, from its start to its end.
pub fn check_tokens(data: &[u8]) {
    let source = source(data);
    let Some(lexed) = within_limits(wizc::syntax::lex(&source, Level::CURRENT)) else {
        return;
    };
    let mut cursor = 0_u32;
    for token in &lexed.tokens {
        assert_eq!(token.span.start, cursor);
        assert!(token.span.end >= token.span.start);
        assert!(source.is_char_boundary(token.span.start as usize));
        assert!(source.is_char_boundary(token.span.end as usize));
        cursor = token.span.end;
    }
    assert_eq!(cursor as usize, source.len());
}

/// Parsing is lossless, and every node's span and child index lies inside the source and the tree.
pub fn check_tree(data: &[u8]) {
    let source = source(data);
    let Some(lexed) = within_limits(wizc::syntax::lex(&source, Level::CURRENT)) else {
        return;
    };
    let Some(parsed) = within_limits(wizc::syntax::parse(&source, Level::CURRENT)) else {
        return;
    };
    assert_eq!(parsed.tree.reconstruct(&lexed, &source), source);
    assert!((parsed.tree.root.0 as usize) < parsed.tree.nodes.len());
    for node in &parsed.tree.nodes {
        assert!(node.span.end >= node.span.start);
        assert!((node.span.end as usize) <= source.len());
        for child in &node.children {
            match child {
                Child::Node(id) => assert!((id.0 as usize) < parsed.tree.nodes.len()),
                Child::Token(index) => assert!((*index as usize) < lexed.tokens.len()),
            }
        }
    }
}

/// Formatting a formattable source gives a fixed point.
pub fn check_formatting(data: &[u8]) {
    let source = source(data);
    let Ok(once) = wizc::fmt::format(&source) else {
        return;
    };
    let twice = wizc::fmt::format(&once).expect("formatter output remains formattable");
    assert_eq!(once, twice);
}

/// Decoding an image never panics or overreaches, an image that decodes and verifies is the one
/// encoding of its program, and its run never panics: with the VM's type oracle on, never holds a
/// register at another type than the verifier proved. The answer is an accepted image's program, with what its
/// run on the VM showed when it has a `main` that ends within the step bound.
pub fn check_image(data: &[u8]) -> Option<(Program, Option<Shown>)> {
    const STEPS: u64 = 200_000;
    let program = wizir::image::decode(data).ok()?;
    let encoded = wizir::image::encode(&program).expect("a decoded program encodes");
    assert_eq!(
        encoded, data,
        "an accepted image re-encodes to the same bytes"
    );
    if program.main.is_none() {
        return Some((program, None));
    }
    let launch = wizexec::authority::Launch::unflagged_for(&program);
    let mut stopped = false;
    let vm = shown(|driver, profile| {
        let (outcome, bounded) =
            wizc::vm::run_compiled_main_within(&program, &launch, driver, profile, STEPS);
        stopped = bounded;
        outcome
    });
    Some((program, (!stopped).then_some(vm)))
}

/// Checking a program that parses cleanly never panics and finds the same diagnostics twice, and under a work budget
/// the input's first byte picks, it finds them within that budget or stops at it.
pub fn check_program(data: &[u8]) {
    let Some(&budget) = data.first() else {
        return;
    };
    let Ok(modules) = syntax_clean_modules(&source(data)) else {
        return;
    };
    let found = checked_diagnostics(project::check_modules(&modules, 0));
    assert_eq!(
        checked_diagnostics(project::check_modules(&modules, 0)),
        found,
        "checking twice found different diagnostics"
    );
    let work = 1_u64 << (budget % 33);
    let profile = CompilerLimits {
        work,
        ..CompilerLimits::V1
    }
    .validate()
    .expect("the work is within profile v1");
    let request = CompilerRequest::new(profile);
    let database = RootDatabase::default();
    let checked = project::check_modules_with_request(&request, &database, &modules, 0);
    if let Some(checked) = within_limits(checked) {
        assert_eq!(
            checked_diagnostics(Ok(checked)),
            found,
            "a budget that sufficed changed the diagnostics"
        );
        let charged = request.usage().work;
        assert!(charged <= work, "charged {charged} of a {work} budget");
    }
}

fn checked_diagnostics(
    checked: Result<Checked, CompilerError>,
) -> Result<Vec<Vec<Diagnostic>>, CompilerError> {
    checked.map(|checked| {
        checked
            .module_tables()
            .iter()
            .map(|tables| tables.diagnostics.clone())
            .collect()
    })
}

const PORTABLE_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct Console {
    written: usize,
}

impl wizrt::TargetDriver for Console {
    wizrt::refuse_all_but_console!();

    fn stdout(&mut self, text: &str) -> Result<(), wizrt::WriteFailed> {
        self.written += text.len();
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> Result<(), wizrt::WriteFailed> {
        self.written += text.len();
        Ok(())
    }
}

/// A portable artifact that decodes re-encodes to its own bytes, and running any input ends within its step,
/// frame, register and output bounds without a panic.
pub fn check_portable_artifact(data: &[u8]) {
    if let Ok(image) = wizrt::decode(data) {
        let encoded = wizrt::encode(&image).expect("a decoded artifact encodes");
        assert_eq!(
            encoded, data,
            "an accepted artifact re-encodes to the same bytes"
        );
    }
    let limits = wizrt::ExecutionLimits::new(100_000, 256, 65_536)
        .with_max_output_bytes(PORTABLE_OUTPUT_BYTES);
    let mut console = Console::default();
    let _ = wizrt::run_with_limits(data, &mut console, limits);
    assert!(
        console.written <= PORTABLE_OUTPUT_BYTES,
        "wrote {} bytes past a {PORTABLE_OUTPUT_BYTES}-byte bound",
        console.written
    );
}

/// Parsing a package file is bounded, and what parses emits text that parses to the same thing.
pub fn check_package_file(data: &[u8]) {
    let text = source(data);
    let request = CompilerRequest::new(CompilerProfile::default());
    if let Ok(doc) = package::parse_doc(&request, "wzi.toml", &text) {
        let emitted = package::emit(&doc);
        let again = package::parse_doc(&request, "wzi.toml", &emitted)
            .expect("emitted package text parses");
        assert_eq!(package::emit(&again), emitted);
    }
    for root in [true, false] {
        let _ = package::parse_package_file(&request, "wzi.toml", &text, root);
    }
    let _ = Lock::parse(&request, "wzi.lock", &text);
    let usage = request.usage();
    let bound = 64 * 8 * (text.len() as u64 + 1);
    assert!(
        usage.storage <= bound,
        "storage {} over {bound}",
        usage.storage
    );
}

fn version(minor: u32) -> Version {
    Version {
        major: 1,
        minor,
        patch: 0,
    }
}

fn identity(name: &str) -> Identity {
    Identity::of("main", name, version(0))
}

type Needs = Vec<(Identity, Version)>;
type Table = std::collections::BTreeMap<(Identity, Version), Needs>;

/// Every version reachable from `root`, found by closing a set rather than by walking, and the greatest of each identity.
fn oracle(root: &[(Identity, Version)], table: &Table) -> Needs {
    let mut reached: std::collections::BTreeSet<(Identity, Version)> =
        root.iter().cloned().collect();
    loop {
        let more: Vec<_> = reached
            .iter()
            .flat_map(|node| table[node].iter().cloned())
            .filter(|node| !reached.contains(node))
            .collect();
        if more.is_empty() {
            break;
        }
        reached.extend(more);
    }
    let mut best: std::collections::BTreeMap<Identity, Version> = std::collections::BTreeMap::new();
    for (id, v) in reached {
        let held = best.entry(id).or_insert(v);
        *held = (*held).max(v);
    }
    best.into_iter().collect()
}

/// Selection is the greatest minimum over everything reachable, whatever the order and however the requirements loop, and the lock it yields holds up offline.
pub fn check_package_resolution(data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let mut cursor = 0;
    let mut below = |bound: u32| {
        let byte = data[cursor % data.len()];
        cursor += 1;
        u32::from(byte) % bound
    };
    let names = ["a", "b", "c", "d", "e"];
    let mut table = Table::new();
    for name in names {
        for minor in 0..3 {
            let mut needs = Vec::new();
            for dependency in names {
                if dependency != name && below(4) == 0 {
                    needs.push((identity(dependency), version(below(3))));
                }
            }
            table.insert((identity(name), version(minor)), needs);
        }
    }
    let mut root = Vec::new();
    for name in names {
        if below(2) == 0 {
            root.push((identity(name), version(below(3))));
        }
    }
    let select = |root: &[(Identity, Version)], table: &Table| {
        let request = CompilerRequest::new(CompilerProfile::default());
        let chosen = package::select(&request, root, &mut |identity, version| {
            Ok(table[&(identity.clone(), version)].clone())
        })
        .expect("a bounded universe resolves");
        (chosen, request.usage())
    };
    let (chosen, usage) = select(&root, &table);
    assert!(
        chosen.is_empty() || usage.work > 0,
        "selection charged nothing"
    );
    assert_eq!(
        chosen,
        oracle(&root, &table),
        "not the greatest reachable minimum"
    );
    let mut reversed = root.clone();
    reversed.reverse();
    let mut reordered = table.clone();
    for needs in reordered.values_mut() {
        needs.reverse();
    }
    assert_eq!(
        select(&reversed, &reordered).0,
        chosen,
        "order changed the result"
    );
    let held: std::collections::BTreeMap<_, _> = chosen.iter().cloned().collect();
    for (id, minimum) in &root {
        assert!(held.get(id).is_some_and(|chosen| chosen >= minimum));
    }
    for (id, chosen_version) in &chosen {
        for (needed, minimum) in &table[&(id.clone(), *chosen_version)] {
            assert!(held[needed] >= *minimum, "an unsatisfied requirement");
        }
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let kept = package::reachable(&request, &root, &chosen, &|need| table[need].clone())
        .expect("reachability resolves");
    let members: Vec<_> = kept
        .iter()
        .map(|need| (need.clone(), table[need].clone()))
        .collect();
    assert_eq!(
        package::verify(&request, &root, &members).expect("verifies"),
        None,
        "a lock the resolver writes does not hold up offline"
    );
    let rows = kept
        .iter()
        .map(|(id, chosen_version)| LockedPackage {
            name: id.name.clone(),
            version: *chosen_version,
            source: LockSource::Registry(id.registry.clone()),
            tree: wizexec::sha256::sha256_hex(format!("{} {chosen_version}", id.name).as_bytes()),
            dependencies: Vec::new(),
            declared: Vec::new(),
            inferred: Vec::new(),
            native: Vec::new(),
            plugins: Vec::new(),
            components: Vec::new(),
            provenance: None,
            yanked: false,
        })
        .collect();
    let lock = Lock::new("0.3.0", "root", rows, Vec::new());
    let text = lock.emit();
    let request = CompilerRequest::new(CompilerProfile::default());
    let parsed = Lock::parse(&request, "wzi.lock", &text).expect("an emitted lock parses");
    assert_eq!(parsed, lock);
    assert_eq!(parsed.emit(), text);
}

pub fn source(data: &[u8]) -> String {
    String::from_utf8_lossy(&data[..data.len().min(MAX_SOURCE_BYTES)]).into_owned()
}

fn syntax_clean_modules(source: &str) -> Result<Vec<ModuleData>, String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned())
            .map_err(|error| error.to_string())?,
    ])
    .map_err(|error| error.to_string())?;
    for module in &modules {
        let found = module.syntax_diagnostics();
        if !found.is_empty() {
            return Err(format!("the source has syntax diagnostics: {found:?}"));
        }
    }
    Ok(modules)
}

#[cfg(test)]
mod seed_tests;
