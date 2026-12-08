#[path = "../../crates/wizc/tests/support/generated.rs"]
mod generated;

use std::io::Read;

use wizc::RootDatabase;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Diagnostic;
use wizc::interp::{self, ModuleUnit};
use wizc::package::{self, Identity, Lock, LockSource, LockedPackage, Version};
use wizc::project::{self, ModuleData};
use wizc::syntax::tree::Child;
use wizc::vm;

const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_INPUT_BYTES: u64 = 1024 * 1024;

/// The generator's draws read from the input, one byte each, and 0 once it runs out, so a shorter input is a simpler
/// program and every input names one (Hypothesis, ECOOP 2020; Zest, ISSTA 2019); each draw's bound is kept.
struct ByteChoices<'bytes> {
    bytes: &'bytes [u8],
    bounds: Vec<usize>,
}

impl generated::Choices for ByteChoices<'_> {
    fn below(&mut self, n: usize) -> usize {
        let byte = self.bytes.get(self.bounds.len()).copied().unwrap_or(0);
        self.bounds.push(n);
        usize::from(byte) % n
    }
}

fn choices(bytes: &[u8]) -> ByteChoices<'_> {
    ByteChoices {
        bytes,
        bounds: Vec::new(),
    }
}

/// The bound of each draw `engine_parties` makes from `data`, in order: what a mutation must stay within.
pub fn party_bounds(data: &[u8]) -> Vec<usize> {
    let mut drawn = choices(data);
    generated::rich_program(&mut drawn);
    drawn.bounds
}

/// The invariant the fuzz target `name` (a `[[bin]]` of this crate) holds every input to.
pub fn target(name: &str) -> Option<fn(&[u8])> {
    Some(match name {
        "lexer" => check_tokens,
        "parser" => check_tree,
        "formatter_idempotence" => check_formatting,
        "backend_differential" => check_backends,
        "package_file_parser" => check_package_file,
        "package_resolver" => check_package_resolution,
        "wirm_image" => check_image,
        "checker" => check_program,
        "portable_artifact" => check_portable_artifact,
        "engine_parties" => check_parties,
        _ => return None,
    })
}

/// The entry point of every fuzz target: its invariant over standard input.
pub fn run(name: &str) {
    let check =
        target(name).unwrap_or_else(|| panic!("no invariant is written for fuzz target {name}"));
    check(&input());
}

pub fn input() -> Vec<u8> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("read fuzz input");
    bytes
}

/// Lexing tiles the source with tokens on character boundaries, from its start to its end.
pub fn check_tokens(data: &[u8]) {
    let source = source(data);
    let lexed = wizc::syntax::lex(&source).expect("bounded source lexes within profile v1");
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
    let lexed = wizc::syntax::lex(&source).expect("bounded source lexes within profile v1");
    let parsed = wizc::syntax::parse(&source).expect("bounded source parses within profile v1");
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

/// A generated program gives the same answer on the tree walker, the VM and native code.
pub fn check_backends(data: &[u8]) {
    if data.len() > 4096 {
        return;
    }
    compare_backends(&generated_source(data)).unwrap_or_else(|error| panic!("{error}"));
}

/// A generated rich program agrees on every party ([`compare_parties`]).
pub fn check_parties(data: &[u8]) {
    if data.len() > 4096 {
        return;
    }
    compare_parties(&party_source(data)).unwrap_or_else(|error| panic!("{error}"));
}

/// The program a choice target generates from `data`: what one of its crashes reproduces from source.
pub fn generated_program(name: &str, data: &[u8]) -> Option<String> {
    Some(match name {
        "backend_differential" => generated_source(data),
        "engine_parties" => party_source(data),
        _ => return None,
    })
}

pub type SourceCheck = fn(&str) -> Result<(), String>;

/// The check a choice target's invariant holds a generated program to, so a reduced program is judged the same way.
pub fn source_check(name: &str) -> Option<SourceCheck> {
    Some(match name {
        "backend_differential" => compare_backends,
        "engine_parties" => compare_parties,
        _ => return None,
    })
}

fn generated_source(data: &[u8]) -> String {
    generated::assemble(&generated::program(&mut choices(data)))
}

fn party_source(data: &[u8]) -> String {
    generated::assemble(&generated::probed(&generated::rich_program(&mut choices(
        data,
    ))))
}

pub fn compare_backends(source: &str) -> Result<(), String> {
    let modules = syntax_clean_modules(source)?;
    let checked = clean_check(&modules)?;
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let arguments = vec!["main.wzi".to_owned()];
    let mut walked = Vec::new();
    let walked_panic = interp::run_main(
        &checked,
        &units,
        arguments.clone(),
        interp::eval::TEST_SEED,
        &mut walked,
    )
    .err()
    .unwrap_or_default();
    let mut compiled = Vec::new();
    let compiled_panic = vm::run_main(
        &checked,
        &units,
        arguments,
        interp::eval::TEST_SEED,
        &mut compiled,
    )
    .err()
    .unwrap_or_default();
    if (walked.as_slice(), walked_panic.as_str()) != (compiled.as_slice(), compiled_panic.as_str())
    {
        return Err(format!(
            "backend divergence\n{source}\ntree: {:?}\nvm: {:?}",
            (String::from_utf8_lossy(&walked), walked_panic),
            (String::from_utf8_lossy(&compiled), compiled_panic)
        ));
    }
    Ok(())
}

/// A rich generated program, probed after every statement of `main`, gives the same output and exit to every party
/// that covers it: the VM, native code, unoptimized native code and the reference oracle, compared at each probe
/// as JIT-Picking compares its state hashes (Bernhard et al., CCS 2022).
pub fn compare_parties(source: &str) -> Result<(), String> {
    let outcomes = generated::parties_outcome(source)
        .map_err(|why| format!("the generator wrote a program that {why}\n{source}"))?;
    for ((party, _), outcome) in generated::PARTIES.iter().zip(&outcomes).skip(1) {
        if outcome.is_some() && *outcome != outcomes[0] {
            return Err(format!(
                "{party} diverged from the VM\n{source}\nvm: {:?}\n{party}: {outcome:?}",
                outcomes[0]
            ));
        }
    }
    Ok(())
}

/// Decoding an image never panics or overreaches, and an image that decodes and verifies is the one encoding of its program.
pub fn check_image(data: &[u8]) {
    if let Ok(program) = wizir::image::decode(data) {
        let encoded = wizir::image::encode(&program).expect("a decoded program encodes");
        assert_eq!(
            encoded, data,
            "an accepted image re-encodes to the same bytes"
        );
    }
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
    match project::check_modules_with_request(&request, &RootDatabase::default(), &modules, 0) {
        Ok(checked) => {
            assert_eq!(
                checked_diagnostics(Ok(checked)),
                found,
                "a budget that sufficed changed the diagnostics"
            );
            let charged = request.usage().work;
            assert!(charged <= work, "charged {charged} of a {work} budget");
        }
        Err(
            CompilerError::BudgetExceeded { .. }
            | CompilerError::MeterOverflow { .. }
            | CompilerError::AllocationFailed,
        ) => {}
        Err(error) => panic!("checking under a budget failed otherwise: {error}"),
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
            return Err(format!(
                "generated source has syntax diagnostics: {found:?}"
            ));
        }
    }
    Ok(modules)
}

fn clean_check(modules: &[ModuleData]) -> Result<Checked, String> {
    let checked = project::check_modules(modules, 0).map_err(|error| error.to_string())?;
    for tables in checked.module_tables() {
        let errors: Vec<_> = tables
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
            .collect();
        if !errors.is_empty() {
            return Err(format!("generated source does not check: {errors:?}"));
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod seed_tests;
