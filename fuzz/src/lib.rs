#[path = "../../crates/wizc/tests/support/generated.rs"]
mod generated;

use std::io::Read;

use wizc::api::ProgramView;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Diagnostic;
use wizc::interp::{self, ModuleUnit};
use wizc::package::{self, Identity, Lock, LockSource, LockedPackage, Version};
use wizc::project::{self, ModuleData};
use wizc::vm;

pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MAX_INPUT_BYTES: u64 = 1024 * 1024;

pub type Diagnostics = Vec<PublishedDiagnostic>;

#[derive(PartialEq, Eq, Debug)]
pub struct PublishedDiagnostic {
    file: String,
    start: u32,
    end: u32,
    message: String,
}

struct ByteChoices<'bytes> {
    bytes: &'bytes [u8],
    cursor: usize,
}

impl<'bytes> ByteChoices<'bytes> {
    fn new(bytes: &'bytes [u8]) -> Option<Self> {
        (!bytes.is_empty()).then_some(Self { bytes, cursor: 0 })
    }
}

impl generated::Choices for ByteChoices<'_> {
    fn below(&mut self, n: usize) -> usize {
        let byte = self.bytes[self.cursor % self.bytes.len()];
        self.cursor += 1;
        usize::from(byte) % n
    }
}

pub fn input() -> Vec<u8> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("read fuzz input");
    bytes
}

pub fn generated_source(data: &[u8]) -> Option<String> {
    let mut choices = ByteChoices::new(data)?;
    Some(generated::assemble(&generated::program(&mut choices)))
}

pub fn diagnostic_count(found: &[Diagnostic]) -> u64 {
    u64::try_from(found.len()).expect("fuzz inputs stay within the source bound")
}

pub fn profile(data: &[u8]) -> CompilerProfile {
    let defaults = CompilerLimits::V1;
    let pick = |index: usize, maximum: u64| {
        let byte = data.get(index).copied().unwrap_or_default();
        match byte % 6 {
            0 => 0,
            1 => 1.min(maximum),
            2 => 8.min(maximum),
            3 => 64.min(maximum),
            4 => (maximum / 1024).max(1).min(maximum),
            _ => maximum,
        }
    };
    CompilerLimits {
        source_bytes: pick(0, defaults.source_bytes),
        operation_source_bytes: pick(1, defaults.operation_source_bytes),
        modules: pick(2, defaults.modules),
        import_edges: pick(3, defaults.import_edges),
        program_targets: pick(4, defaults.program_targets),
        work: pick(5, defaults.work),
        storage: pick(6, defaults.storage),
        diagnostics: pick(7, defaults.diagnostics),
        answer_bytes: pick(8, defaults.answer_bytes),
    }
    .validate()
    .expect("selected limits are within profile v1")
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

/// Parsing a package file is bounded, and what parses emits text that parses to the same thing.
pub fn check_package_file(data: &[u8]) {
    let text = source(data, 0, MAX_SOURCE_BYTES);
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
    let mut best: std::collections::BTreeMap<Identity, Version> = Default::default();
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
    let mut table: Table = Default::default();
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
            tree: wizc::sha256::sha256_hex(format!("{} {chosen_version}", id.name).as_bytes()),
            dependencies: Vec::new(),
            declared: Vec::new(),
            inferred: Vec::new(),
            native: Vec::new(),
            plugins: Vec::new(),
            provenance: None,
            yanked: false,
        })
        .collect();
    let lock = Lock::new("0.0.1", "root", rows, Vec::new());
    let text = lock.emit();
    let request = CompilerRequest::new(CompilerProfile::default());
    let parsed = Lock::parse(&request, "wzi.lock", &text).expect("an emitted lock parses");
    assert_eq!(parsed, lock);
    assert_eq!(parsed.emit(), text);
}

pub fn source(data: &[u8], skip: usize, maximum: usize) -> String {
    let start = skip.min(data.len());
    String::from_utf8_lossy(&data[start..data.len().min(start + maximum)]).into_owned()
}

pub fn diagnostics(view: ProgramView<'_>) -> Diagnostics {
    view.diagnostics()
        .expect("bounded diagnostics query completes")
        .into_iter()
        .map(|entry| PublishedDiagnostic {
            file: entry.file,
            start: entry.diagnostic.span.start,
            end: entry.diagnostic.span.end,
            message: format!("{}:{}", entry.diagnostic.code, entry.diagnostic.message),
        })
        .collect()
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
