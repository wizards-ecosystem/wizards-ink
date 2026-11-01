#[path = "../../crates/wizc/tests/support/generated.rs"]
mod generated;

use std::io::Read;

use wizc::api::ProgramView;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerLimits, CompilerProfile};
use wizc::diagnostics::Diagnostic;
use wizc::interp::{self, ModuleUnit};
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
