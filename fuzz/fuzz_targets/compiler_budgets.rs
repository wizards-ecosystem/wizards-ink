use std::sync::Arc;

use wizc::RootDatabase;
use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest, CompilerUsage};
use wizc::project::{self, ModuleData};

#[derive(Clone, Copy)]
enum Phase {
    Lex,
    Parse,
    Lower,
    Analyze,
    Check,
    Format,
}

#[derive(PartialEq, Eq, Debug)]
enum Outcome {
    Success(u64),
    Refused(&'static str, u64),
    Compiler(CompilerError),
}

fn main() {
    let data = wizards_ink_fuzz::input();
    let profile = wizards_ink_fuzz::profile(&data);
    let source = wizards_ink_fuzz::source(&data, 9, 8 * 1024);
    let limits = profile.limits();
    let source_limits_require_refusal =
        !source.is_empty() && (limits.source_bytes == 0 || limits.operation_source_bytes == 0);
    for phase in [
        Phase::Lex,
        Phase::Parse,
        Phase::Lower,
        Phase::Analyze,
        Phase::Check,
        Phase::Format,
    ] {
        let first = observe(profile, &source, phase);
        let second = observe(profile, &source, phase);
        assert_eq!(first, second);
        if source_limits_require_refusal {
            assert!(matches!(
                first.0,
                Outcome::Compiler(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

fn observe(profile: CompilerProfile, source: &str, phase: Phase) -> (Outcome, CompilerUsage) {
    let request = CompilerRequest::new(profile);
    let db = RootDatabase::default();
    let outcome = match phase {
        Phase::Lex => arc_phase(
            &request,
            wizc::syntax::lex_with_request(&request, source),
            |lexed| wizards_ink_fuzz::diagnostic_count(&lexed.diagnostics),
        ),
        Phase::Parse => arc_phase(
            &request,
            wizc::syntax::parse_with_request(&request, source),
            |parsed| wizards_ink_fuzz::diagnostic_count(&parsed.diagnostics),
        ),
        Phase::Lower => arc_phase(
            &request,
            wizc::lower::lower_with_request(&request, source),
            |lowered| wizards_ink_fuzz::diagnostic_count(&lowered.diagnostics),
        ),
        Phase::Analyze => analyze_phase(&request, &db, source),
        Phase::Check => check_phase(&request, &db, source),
        Phase::Format => format_phase(&request, &db, source),
    }
    .unwrap_or_else(Outcome::Compiler);
    let answer = match prepare_outcome(&request, &outcome) {
        Ok(answer) => answer,
        Err(error) => return (Outcome::Compiler(error), request.usage()),
    };
    let publication = request.try_publish();
    let usage = request.usage();
    drop(answer);
    match publication {
        Ok(()) => (outcome, usage),
        Err(error) => (Outcome::Compiler(error), usage),
    }
}

fn arc_phase<T>(
    request: &CompilerRequest,
    result: Result<Arc<T>, CompilerError>,
    detail: impl FnOnce(&T) -> u64,
) -> Result<Outcome, CompilerError> {
    let value = result?;
    let detail = detail(&value);
    value.retire_with_request(request)?;
    Ok(Outcome::Success(detail))
}

fn analyze_phase(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<Outcome, CompilerError> {
    let module = analyze(request, db, source)?;
    let detail = module.ast().items.len() as u64;
    retire_module(request, module)?;
    Ok(Outcome::Success(detail))
}

fn check_phase(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<Outcome, CompilerError> {
    let module = analyze(request, db, source)?;
    project::admit_module_data_collection_owner(request)?;
    let mut initial = Vec::new();
    let mut initial_capacity = 0;
    request.push_vec(&mut initial, &mut initial_capacity, module)?;
    let modules = project::with_prelude_with_request(request, db, initial)?;
    let checked = project::check_modules_with_request(request, db, &modules, 0);
    match checked {
        Ok(checked) => {
            let detail = checked
                .module_tables()
                .iter()
                .map(|tables| wizards_ink_fuzz::diagnostic_count(&tables.diagnostics))
                .sum();
            let modules_retirement = retire_modules(request, modules);
            let checked_retirement = checked.retire_with_request(request);
            modules_retirement?;
            checked_retirement?;
            Ok(Outcome::Success(detail))
        }
        Err(error) => {
            retire_modules(request, modules)?;
            Err(error)
        }
    }
}

fn format_phase(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<Outcome, CompilerError> {
    match wizc::fmt::format_file_with_request(request, db, "main.wzi", source) {
        Ok(formatted) => {
            let detail = formatted.len() as u64;
            formatted.retire_with_request(request)?;
            Ok(Outcome::Success(detail))
        }
        Err(wizc::fmt::FormatError::Compiler(error)) => Err(error),
        Err(wizc::fmt::FormatError::Diagnostics(found)) => {
            let detail = wizards_ink_fuzz::diagnostic_count(&found);
            found.retire_with_request(request)?;
            Ok(Outcome::Refused("format-diagnostics", detail))
        }
    }
}

fn prepare_outcome(request: &CompilerRequest, outcome: &Outcome) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_format(format_args!("{outcome:?}"))?;
    answer.finish()
}

fn analyze(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<ModuleData, CompilerError> {
    project::admit_module_data_owner(request)?;
    project::analyze_source_with_request(request, db, "main", "main.wzi", source.to_owned())
}

fn retire_module(request: &CompilerRequest, module: ModuleData) -> Result<(), CompilerError> {
    let retirement = request
        .poll()
        .and_then(|()| project::charge_module_data_retirement_walk(request, &module));
    drop(module);
    retirement
}

fn retire_modules(
    request: &CompilerRequest,
    modules: Vec<ModuleData>,
) -> Result<(), CompilerError> {
    let retirement = request
        .poll()
        .and_then(|()| project::charge_module_data_collection_retirement_walk(request, &modules));
    drop(modules);
    retirement
}
