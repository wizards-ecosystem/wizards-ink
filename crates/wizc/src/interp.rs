pub mod builtins;
pub mod eval;
mod failure;
pub(crate) mod heap;
mod key;
pub mod value;

pub(crate) use crate::execution::CallAdmission;

use std::fmt;
use std::io::Write;

use crate::ast;
use crate::authority::Launch;
use crate::check::types::ModuleId;
use crate::check::{Checked, MainAbi, MainEntry};
use crate::execution::{
    ConfigurationError, ExecutionProfile, FailureCause, FailureSite, ResourceLimit,
};
use crate::span::Span;

use eval::{Interp, Signal};
use value::{Value, WzList};

/// What the tree-walker says when it meets something only the VM implements.
/// The tree-walker is the v0.1 reference backend and is frozen there; green
/// threads need frames that are data, which is the VM's whole design.
pub const VM_ONLY: &str = "structured concurrency needs the bytecode VM: drop `--tree-walk`";

/// How many frames to print at each end of a long stack trace.
const TRACE_ENDS: usize = 8;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ExecutionError {
    Configuration(ConfigurationError),
    NotAssembled,
    UnitCount {
        expected: usize,
        found: usize,
    },
    UnitMismatch {
        index: usize,
        expected: String,
    },
    InvalidEntry,
    PreludeEntry,
    SyntaxErrors {
        module: String,
    },
    CheckingErrors,
    ProgramMismatch,
    InvalidBytecode {
        body: Option<u32>,
        pc: Option<u32>,
        invariant: &'static str,
    },
}

impl From<ConfigurationError> for ExecutionError {
    fn from(error: ConfigurationError) -> Self {
        Self::Configuration(error)
    }
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::NotAssembled => formatter.write_str(
                "the checked program is not bound to loaded modules; assemble it with `project::check_modules`",
            ),
            Self::UnitCount { expected, found } => write!(
                formatter,
                "the checker saw {expected} modules but execution received {found}"
            ),
            Self::UnitMismatch { index, expected } => write!(
                formatter,
                "execution module {index} is not the checked `{expected}` module"
            ),
            Self::InvalidEntry => formatter.write_str("the checked entry module is invalid"),
            Self::PreludeEntry => formatter.write_str("the prelude cannot be an entry module"),
            Self::SyntaxErrors { module } => {
                write!(formatter, "`{module}` has syntax errors and cannot execute")
            }
            Self::CheckingErrors => {
                formatter.write_str("a program with checking errors cannot execute")
            }
            Self::ProgramMismatch => {
                formatter.write_str("the bytecode program belongs to a different check")
            }
            Self::InvalidBytecode { body, pc, invariant } => {
                formatter.write_str("internal bytecode invariant failed")?;
                if let Some(body) = body {
                    write!(formatter, " in body {body}")?;
                }
                if let Some(pc) = pc {
                    write!(formatter, " at instruction {pc}")?;
                }
                write!(formatter, ": {invariant}")
            }
        }
    }
}

impl std::error::Error for ExecutionError {}

/// One loaded module: name, on-disk path, source, and lowered AST.
#[derive(Debug)]
pub struct ModuleUnit<'source> {
    pub name: String,
    pub path: String,
    pub source: &'source str,
    pub ast: &'source ast::Module,
    assembly: Option<&'source std::sync::Arc<crate::project::AnalysisIdentity>>,
}

impl<'source> ModuleUnit<'source> {
    pub(crate) fn bound(module: &'source crate::project::ModuleData) -> Self {
        Self {
            name: module.name.clone(),
            path: module.path.clone(),
            source: &module.source,
            ast: module.ast(),
            assembly: Some(module.execution_identity()),
        }
    }

    pub fn unbound(
        name: String,
        path: String,
        source: &'source str,
        ast: &'source ast::Module,
    ) -> Self {
        Self {
            name,
            path,
            source,
            ast,
            assembly: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Panic {
    pub message: String,
    pub cause: FailureCause,
    pub module: ModuleId,
    pub span: Span,
    pub stack: Vec<StackEntry>,
    pub suppressed: Vec<Self>,
    pub(crate) unwind_module: ModuleId,
    pub(crate) unwind_span: Span,
}

impl Panic {
    pub(crate) fn resource_limit(
        limit: ResourceLimit,
        module: ModuleId,
        span: Span,
        stack: Vec<StackEntry>,
    ) -> Self {
        Self {
            message: limit.to_string(),
            cause: FailureCause::ResourceLimit(limit),
            module,
            span,
            stack,
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StackEntry {
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
}

#[derive(Debug)]
pub struct TestOutcome {
    /// Every test, in the order they were written.
    pub tests: Vec<TestRun>,
}

impl TestOutcome {
    pub fn passed(&self) -> usize {
        self.tests.iter().filter(|t| t.failure.is_none()).count()
    }

    pub fn failed(&self) -> usize {
        self.tests.iter().filter(|t| t.failure.is_some()).count()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunOutcome {
    pub code: u8,
    /// A recoverable error returned by the entry point, rendered for its host.
    pub entry_error: Option<String>,
    pub failure: Option<String>,
    pub failure_detail: Option<Panic>,
    pub configuration_error: Option<ConfigurationError>,
}

impl RunOutcome {
    pub fn configuration_refusal(error: ConfigurationError) -> Self {
        Self {
            code: 1,
            entry_error: None,
            failure: Some(format!("error: {error}")),
            failure_detail: None,
            configuration_error: Some(error),
        }
    }
}

/// One test block, and what running it produced.
///
/// The output is captured per test rather than written straight through.
/// Sharing one stream meant everything printed arrived in a single block
/// before any result line, with nothing to say which test wrote which line:
/// and the block's order and the result lines' order were not even the same.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TestRun {
    pub name: String,
    /// What this test printed.
    pub output: String,
    /// The rendered panic, when it failed.
    pub failure: Option<String>,
    pub failure_detail: Option<Panic>,
}

/// Runs `fn main()` of the entry module, writing guest stdout to `out`.
///
/// The returned error is the rendered entry error, panic report, explicit
/// nonzero exit, or captured guest stderr explaining a failed run. Use
/// [`run_main_with_driver`] when the host needs the complete outcome and
/// separate output streams.
///
/// `seed` fixes every draw `std.random` makes. Scheduling is deterministic
/// already, so a program with a seed is reproducible from it
/// ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    args: Vec<String>,
    seed: u64,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut stderr = Vec::new();
    let launch = Launch::unflagged(checked);
    let mut driver = crate::runtime::ProductionDriver::new(args, seed, out, &mut stderr);
    let outcome = run_main_with_driver(checked, units, &launch, &mut driver);
    drop(driver);
    production_result(outcome, &stderr)
}

pub(crate) fn production_result(outcome: RunOutcome, stderr: &[u8]) -> Result<(), String> {
    match (outcome.code, outcome.entry_error, outcome.failure) {
        (0, None, None) => Ok(()),
        (_, _, Some(failure)) => Err(failure),
        (_, Some(error), None) => Err(error),
        (_, None, None) if !stderr.is_empty() => Err(String::from_utf8_lossy(stderr).into_owned()),
        (code, None, None) => Err(format!("process exited with code {code}")),
    }
}

pub fn run_main_with_driver(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
) -> RunOutcome {
    run_main_with_profile(checked, units, launch, driver, ExecutionProfile::default())
}

pub fn run_main_with_profile(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    launch: &Launch,
    driver: &mut dyn crate::runtime::RuntimeDriver,
    profile: ExecutionProfile,
) -> RunOutcome {
    if let Err(error) = validate_execution(checked, units) {
        driver.finish();
        return RunOutcome {
            code: 1,
            entry_error: None,
            failure: Some(format!("error: {error}")),
            failure_detail: None,
            configuration_error: None,
        };
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        driver.finish();
        return RunOutcome {
            code: 1,
            entry_error: None,
            failure: Some(format!(
                "error: `{}` has no `fn main()`",
                unit_of(units, entry).path
            )),
            failure_detail: None,
            configuration_error: None,
        };
    };
    let result = {
        match Interp::with_profile(checked, units, driver, profile) {
            Ok(mut interp) => {
                let args = entry_args(checked, main, launch);
                Ok(interp.call_named_fn_with(main.function, args))
            }
            Err(error) => Err(error),
        }
    };
    let result = match result {
        Ok(result) => result,
        Err(ExecutionError::Configuration(error)) => {
            driver.finish();
            return RunOutcome::configuration_refusal(error);
        }
        Err(_) => unreachable!("the interpreter constructor only validates the driver profile"),
    }
    .map_err(|signal| match *signal {
        Signal::Panic(panic) => Box::new(panic),
        _ => unreachable!("only panics escape a top-level call"),
    });
    main_outcome(result, checked, units, driver)
}

/// What the checked entry ABI takes. The language has no constructor for
/// `Caps`; this is the only place one is made.
pub(crate) fn entry_args(checked: &Checked, entry: MainEntry, launch: &Launch) -> Vec<Value> {
    match entry.abi {
        MainAbi::Ambient => Vec::new(),
        MainAbi::RootCaps => {
            let granted = launch.root().effects().iter().cloned().map(Value::str);
            vec![Value::Struct {
                id: checked.world().caps,
                fields: heap::Heap::new(vec![Value::List(WzList::from_values(granted))]),
            }]
        }
    }
}

pub(crate) fn main_outcome(
    result: Result<value::Value, Box<Panic>>,
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    driver: &mut dyn crate::runtime::RuntimeDriver,
) -> RunOutcome {
    let outcome = match result {
        Ok(value::Value::Enum {
            id,
            variant: 1,
            payload,
        }) if id == checked.world.result => {
            let text = value::render_display(&payload[0], &checked.world);
            RunOutcome {
                code: 1,
                entry_error: Some(text),
                failure: None,
                failure_detail: None,
                configuration_error: None,
            }
        }
        Ok(_) => RunOutcome {
            code: 0,
            entry_error: None,
            failure: None,
            failure_detail: None,
            configuration_error: None,
        },
        Err(panic) => match panic.cause.termination() {
            Some(requested) => {
                let cleanup_failed = suppressed_causes(&panic).any(|failure| {
                    failure.cause.termination().is_none() && !failure.cause.is_cancellation()
                });
                let has_suppressed =
                    suppressed_causes(&panic).any(|failure| !failure.cause.is_cancellation());
                let code = if requested == 0 && cleanup_failed {
                    1
                } else {
                    requested
                };
                let failure = has_suppressed.then(|| render_suppressed(&panic, units));
                RunOutcome {
                    code,
                    entry_error: None,
                    failure,
                    failure_detail: Some(*panic),
                    configuration_error: None,
                }
            }
            None => RunOutcome {
                code: 1,
                entry_error: None,
                failure: Some(render_panic(&panic, units)),
                failure_detail: Some(*panic),
                configuration_error: None,
            },
        },
    };
    driver.finish();
    outcome
}

/// Runs the selected `test` blocks, each on its own output.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
) -> Result<TestOutcome, ExecutionError> {
    run_tests_with_profile(checked, units, seed, filter, ExecutionProfile::default())
}

pub fn run_tests_with_profile(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: ExecutionProfile,
) -> Result<TestOutcome, ExecutionError> {
    validate_execution(checked, units)?;
    let mut tests = Vec::new();
    for index in selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let result = match Interp::with_profile(checked, units, &mut driver, profile) {
            Ok(mut interp) => Ok(interp.call_test(index)),
            Err(error) => Err(error),
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        drop(driver);
        let failure_detail = match result? {
            Ok(()) => None,
            Err(signal) => match *signal {
                Signal::Panic(panic) => Some(panic),
                _ => unreachable!("only panics escape a test"),
            },
        };
        let failure = failure_detail
            .as_ref()
            .map(|panic| render_panic(panic, units));
        tests.push(TestRun {
            name,
            output: String::from_utf8_lossy(&captured).into_owned(),
            failure,
            failure_detail,
        });
    }
    Ok(TestOutcome { tests })
}

pub(crate) fn validate_execution(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<(), ExecutionError> {
    let Some(expected) = checked.execution_modules() else {
        return Err(ExecutionError::NotAssembled);
    };
    if units.len() != expected.len() {
        return Err(ExecutionError::UnitCount {
            expected: expected.len(),
            found: units.len(),
        });
    }
    for (index, (unit, expected)) in units.iter().zip(expected).enumerate() {
        let matches = unit.name == expected.name
            && unit.path == expected.path
            && unit.source == expected.source
            && std::ptr::from_ref(unit.ast) as usize == expected.ast.0
            && unit.assembly.is_some_and(|assembly| {
                expected
                    .assembly
                    .upgrade()
                    .is_some_and(|expected| std::sync::Arc::ptr_eq(assembly, &expected))
            });
        if !matches {
            return Err(ExecutionError::UnitMismatch {
                index,
                expected: expected.name.clone(),
            });
        }
    }
    let Some(entry) = (checked.entry.0 as usize)
        .checked_sub(crate::check::world::STD_MODULES)
        .and_then(|index| expected.get(index))
    else {
        return Err(ExecutionError::InvalidEntry);
    };
    if entry.is_prelude {
        return Err(ExecutionError::PreludeEntry);
    }
    if let Some(module) = expected.iter().find(|module| module.has_syntax_errors) {
        return Err(ExecutionError::SyntaxErrors {
            module: module.name.clone(),
        });
    }
    if checked.has_errors() {
        return Err(ExecutionError::CheckingErrors);
    }
    Ok(())
}

/// The test blocks a filter selects, in the order they were written. `None`
/// selects every one, and a filter selects the tests whose name contains it.
///
/// One rule in one place, so the two backends cannot disagree about which
/// tests a run covered.
pub fn selected(checked: &Checked, filter: Option<&str>) -> Vec<usize> {
    (0..checked.world.tests.len())
        .filter(|&index| match filter {
            Some(text) => checked.world.tests[index].name.contains(text),
            None => true,
        })
        .collect()
}

pub fn render_panic(panic: &Panic, units: &[ModuleUnit<'_>]) -> String {
    let mut out = match &panic.cause {
        FailureCause::ResourceLimit(limit) => format!("{limit}\n"),
        _ => format!("panic: {}\n", panic.message),
    };
    out.push_str(&format!("  --> {}\n", failure_location(panic, units)));
    // A runaway recursion has thousands of identical frames, and the ones
    // worth reading are at the two ends: where it stopped, and how it got
    // started. The middle is counted rather than printed.
    let frames: Vec<&StackEntry> = panic.stack.iter().rev().collect();
    let frame = |entry: &StackEntry, out: &mut String| {
        out.push_str(&format!(
            "  in {} at {}\n",
            entry.name,
            locate(units, entry.module, entry.span)
        ));
    };
    if frames.len() <= TRACE_ENDS * 2 + 1 {
        for entry in frames {
            frame(entry, &mut out);
        }
    } else {
        for entry in &frames[..TRACE_ENDS] {
            frame(entry, &mut out);
        }
        out.push_str(&format!(
            "  ... {} more frames ...\n",
            frames.len() - TRACE_ENDS * 2
        ));
        for entry in &frames[frames.len() - TRACE_ENDS..] {
            frame(entry, &mut out);
        }
    }
    for suppressed in suppressed_causes(panic) {
        render_one_suppressed(suppressed, units, &mut out);
    }
    out
}

fn unit_of<'units>(
    units: &'units [ModuleUnit<'units>],
    module: ModuleId,
) -> &'units ModuleUnit<'units> {
    let index = module.0 as usize - crate::check::world::STD_MODULES;
    units.get(index).unwrap_or_else(|| {
        panic!(
            "every module the checker saw needs a unit to run: assemble the program with `project::with_prelude`"
        )
    })
}

fn suppressed_causes(panic: &Panic) -> impl Iterator<Item = &Panic> {
    let mut pending = panic.suppressed.iter().rev().collect::<Vec<_>>();
    std::iter::from_fn(move || {
        let failure = pending.pop()?;
        pending.extend(failure.suppressed.iter().rev());
        Some(failure)
    })
}

fn render_suppressed(panic: &Panic, units: &[ModuleUnit<'_>]) -> String {
    let mut out = String::new();
    for suppressed in suppressed_causes(panic) {
        if let Some(code) = suppressed.cause.termination() {
            out.push_str(&format!(
                "suppressed exit({code})\n  --> {}\n",
                locate(units, suppressed.module, suppressed.span)
            ));
        } else if !suppressed.cause.is_cancellation() {
            render_one_suppressed(suppressed, units, &mut out);
        }
    }
    out
}

fn failure_location(panic: &Panic, units: &[ModuleUnit<'_>]) -> String {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => match limit.site {
            FailureSite::HostEntry => "host entry (source caller unavailable)".to_string(),
            FailureSite::Source { module, span } => locate(units, module, span),
        },
        _ => locate(units, panic.module, panic.span),
    }
}

fn locate(units: &[ModuleUnit<'_>], module: ModuleId, span: Span) -> String {
    let unit = unit_of(units, module);
    let span = unit.ast.shown_span(span);
    let index = line_index::LineIndex::new(unit.source);
    let pos = index.line_col(line_index::TextSize::new(span.start));
    format!("{}:{}:{}", unit.path, pos.line + 1, pos.col + 1)
}

fn render_one_suppressed(panic: &Panic, units: &[ModuleUnit<'_>], out: &mut String) {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => out.push_str(&format!("suppressed {limit}\n")),
        _ => out.push_str(&format!("suppressed panic: {}\n", panic.message)),
    }
    out.push_str(&format!("  --> {}\n", failure_location(panic, units)));
}
