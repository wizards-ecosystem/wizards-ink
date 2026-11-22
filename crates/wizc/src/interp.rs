pub mod builtins;
pub mod eval;
mod failure;
pub(super) mod heap;
mod key;
mod run_world;
pub mod value;

use std::fmt::{self, Write as _};
use std::io::Write;

use crate::ast;
use crate::authority::Launch;
use crate::check::types::{ModuleId, StructId};
use crate::check::{Checked, MainAbi, MainEntry};
use crate::execution::{
    ConfigurationError, ExecutionProfile, FailureCause, FailureSite, ResourceLimit,
};
use crate::span::Span;

use eval::{Interp, Signal};
pub use run_world::{RunEnum, RunFn, RunStruct, RunWorld};
use value::{Value, WzList};

/// What the tree-walker says when it meets something only the VM implements.
pub const VM_ONLY: &str = "structured concurrency needs the bytecode VM";
pub const COMPONENT_VM_ONLY: &str = "a component runs only on the bytecode VM";
pub const NATIVE_VM_ONLY: &str = "a native binding runs only on the bytecode VM";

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
    /// The compiled program did not pass through its image, which is a compiler defect.
    Image(String),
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
            Self::Image(reason) => write!(formatter, "the compiled program has no image: {reason}"),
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
    assembly: &'source std::sync::Arc<crate::project::AnalysisIdentity>,
}

impl<'source> ModuleUnit<'source> {
    pub(super) fn bound(module: &'source crate::project::ModuleData) -> Self {
        Self {
            name: module.name.clone(),
            path: module.path.clone(),
            source: &module.source,
            ast: module.ast(),
            assembly: module.execution_identity(),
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
    pub(super) unwind_module: ModuleId,
    pub(super) unwind_span: Span,
}

impl Panic {
    pub(super) fn new(
        message: String,
        cause: FailureCause,
        module: ModuleId,
        span: Span,
        stack: Vec<StackEntry>,
    ) -> Self {
        Self {
            message,
            cause,
            module,
            span,
            stack,
            suppressed: Vec::new(),
            unwind_module: module,
            unwind_span: span,
        }
    }

    fn resource_limit(
        limit: ResourceLimit,
        module: ModuleId,
        span: Span,
        stack: Vec<StackEntry>,
    ) -> Self {
        Self::new(
            limit.to_string(),
            FailureCause::ResourceLimit(limit),
            module,
            span,
            stack,
        )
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
        self.tests
            .iter()
            .filter(|test| test.failure.is_none())
            .count()
    }

    pub fn failed(&self) -> usize {
        self.tests
            .iter()
            .filter(|test| test.failure.is_some())
            .count()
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
        let failure = format!("error: {error}");
        Self {
            configuration_error: Some(error),
            ..Self::failed(failure)
        }
    }

    pub(super) fn failed(text: String) -> Self {
        Self {
            failure: Some(text),
            ..Self::exited(1)
        }
    }

    fn exited(code: u8) -> Self {
        Self {
            code,
            entry_error: None,
            failure: None,
            failure_detail: None,
            configuration_error: None,
        }
    }
}

/// One test block, and what running it produced.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TestRun {
    pub name: String,
    /// What this test printed.
    pub output: String,
    /// The rendered panic, when it failed.
    pub failure: Option<String>,
    pub failure_detail: Option<Panic>,
}

/// The entry module's `fn main()`, with guest stdout on `out` and `seed` fixing every `std.random` draw ([ADR-0030]).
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

pub(super) fn production_result(outcome: RunOutcome, stderr: &[u8]) -> Result<(), String> {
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
        return RunOutcome::failed(format!("error: {error}"));
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        driver.finish();
        return RunOutcome::failed(format!(
            "error: `{}` has no `fn main()`",
            unit_of(units, entry).path
        ));
    };
    let result = Interp::with_profile(checked, units, driver, profile).map(|mut interp| {
        let args = entry_args(checked.world.caps, main, launch);
        interp.call_named_fn_with(main.function, args)
    });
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
    main_outcome(result, &RunWorld::of(&checked.world), units, driver)
}

/// What the checked entry ABI takes, the only place a `Caps` is made.
pub(super) fn entry_args(caps: StructId, entry: MainEntry, launch: &Launch) -> Vec<Value> {
    match entry.abi {
        MainAbi::Ambient => Vec::new(),
        MainAbi::RootCaps => vec![root_value(caps, launch)],
    }
}

/// The one `Caps` a launch makes: from the root it was granted, and nowhere else.
pub(super) fn root_value(caps: StructId, launch: &Launch) -> Value {
    let root = launch.root();
    let granted = root.effects().iter().cloned().map(Value::str);
    let bounds = root.bounds().iter().map(|bound| {
        Value::Tuple(heap::Heap::new(vec![
            Value::str(bound.effect.clone()),
            Value::str(bound.target.clone()),
        ]))
    });
    Value::Struct {
        id: caps,
        fields: heap::Heap::new(vec![
            Value::List(WzList::from_values(granted)),
            Value::List(WzList::from_values(bounds)),
        ]),
    }
}

pub(super) fn main_outcome(
    result: Result<Value, Box<Panic>>,
    world: &RunWorld,
    units: &(impl Locate + ?Sized),
    driver: &mut dyn crate::runtime::RuntimeDriver,
) -> RunOutcome {
    let outcome = match result {
        Ok(Value::Enum {
            id,
            variant: 1,
            payload,
        }) if id == world.result => {
            let text = value::render_display(&payload[0], world);
            RunOutcome {
                entry_error: Some(text),
                ..RunOutcome::exited(1)
            }
        }
        Ok(_) => RunOutcome::exited(0),
        Err(panic) => {
            if let Some(requested) = panic.cause.termination() {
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
                    failure,
                    failure_detail: Some(*panic),
                    ..RunOutcome::exited(code)
                }
            } else {
                let failure = render_with(&panic, units);
                RunOutcome {
                    failure_detail: Some(*panic),
                    ..RunOutcome::failed(failure)
                }
            }
        }
    };
    driver.finish();
    outcome
}

/// The selected `test` blocks, each run on its own output.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
) -> Result<TestOutcome, ExecutionError> {
    run_tests_launched(
        checked,
        units,
        seed,
        filter,
        ExecutionProfile::default(),
        &crate::authority::Allowance::default(),
    )
}

pub fn run_tests_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: ExecutionProfile,
    allowance: &crate::authority::Allowance,
) -> Result<TestOutcome, ExecutionError> {
    validate_execution(checked, units)?;
    let mut tests = Vec::new();
    for index in selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut stderr = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), seed, &mut captured, &mut stderr);
        let result =
            Interp::with_profile(checked, units, &mut driver, profile).map(|mut interp| {
                interp
                    .call_test_launched(index, &Launch::for_test(checked, units, index, allowance))
            });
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

pub(super) fn validate_execution(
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
            && expected
                .assembly
                .upgrade()
                .is_some_and(|expected| std::sync::Arc::ptr_eq(unit.assembly, &expected));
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
    if entry.prelude {
        return Err(ExecutionError::PreludeEntry);
    }
    if let Some(module) = expected.iter().find(|module| module.malformed) {
        return Err(ExecutionError::SyntaxErrors {
            module: module.name.clone(),
        });
    }
    if checked.has_errors() {
        return Err(ExecutionError::CheckingErrors);
    }
    Ok(())
}

/// The test blocks of the root package whose name contains a filter, in written order; `None` selects every one.
pub fn selected(checked: &Checked, filter: Option<&str>) -> Vec<usize> {
    let world = &checked.world;
    (0..world.tests.len())
        .filter(|&index| {
            crate::package::owner_of(&world.module(world.tests[index].module).name).is_empty()
        })
        .filter(|&index| match filter {
            Some(text) => checked.world.tests[index].name.contains(text),
            None => true,
        })
        .collect()
}

pub fn render_panic(panic: &Panic, units: &[ModuleUnit<'_>]) -> String {
    render_with(panic, units)
}

pub(crate) trait Locate {
    fn locate(&self, module: ModuleId, span: Span) -> String;
}

impl Locate for [ModuleUnit<'_>] {
    fn locate(&self, module: ModuleId, span: Span) -> String {
        let unit = unit_of(self, module);
        position(
            &unit.path,
            unit.source,
            unit.ast.shown_span(span).start as usize,
        )
    }
}

/// The text of every module, so a running program can render where a failure was.
#[derive(Debug, Default)]
pub struct Locations(Vec<Located>);

#[derive(Debug)]
struct Located {
    path: String,
    source: String,
    shown: crate::ast::ShownSpans,
}

impl Locations {
    pub(crate) fn from_parts(parts: Vec<(String, String, crate::ast::ShownSpans)>) -> Self {
        Self(
            parts
                .into_iter()
                .map(|(path, source, shown)| Located {
                    path,
                    source,
                    shown,
                })
                .collect(),
        )
    }

    /// Each module's shown path, source and shown spans, in module order.
    pub(crate) fn parts(&self) -> impl Iterator<Item = (&str, &str, &crate::ast::ShownSpans)> {
        self.0.iter().map(|located| {
            (
                located.path.as_str(),
                located.source.as_str(),
                &located.shown,
            )
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether rendering `span` of `module` lands on a character of its source.
    pub(crate) fn locatable(&self, module: ModuleId, span: Span) -> bool {
        (module.0 as usize)
            .checked_sub(crate::check::world::STD_MODULES)
            .and_then(|index| self.0.get(index))
            .is_some_and(|located| {
                located
                    .source
                    .is_char_boundary(located.shown.shown(span).start as usize)
            })
    }

    /// Each module shown by a path that does not depend on where the project is checked out:
    /// a relative path as given, an absolute one relative to the entry's project, and a module
    /// outside that project by its package-qualified name.
    pub(crate) fn of(units: &[ModuleUnit<'_>], entry: usize) -> Self {
        let root = units
            .get(entry)
            .map(|unit| std::path::Path::new(&unit.path))
            .filter(|path| path.is_absolute())
            .and_then(std::path::Path::parent)
            .map(|directory| {
                let package = ["src", "tests"]
                    .iter()
                    .any(|name| directory.file_name().is_some_and(|file| file == *name));
                match directory.parent() {
                    Some(root) if package => root,
                    _ => directory,
                }
            });
        let shown = |unit: &ModuleUnit<'_>| {
            let path = std::path::Path::new(&unit.path);
            if !path.is_absolute() {
                return unit.path.clone();
            }
            match root.and_then(|root| path.strip_prefix(root).ok()) {
                Some(inside) => inside
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
                None => unit.name.clone(),
            }
        };
        Self(
            units
                .iter()
                .map(|unit| Located {
                    path: shown(unit),
                    source: unit.source.to_string(),
                    shown: unit.ast.shown_spans(),
                })
                .collect(),
        )
    }
}

impl Locate for Locations {
    fn locate(&self, module: ModuleId, span: Span) -> String {
        let located = self
            .0
            .get(module.0 as usize - crate::check::world::STD_MODULES)
            .expect("every module the checker saw is in the program's locations");
        position(
            &located.path,
            &located.source,
            located.shown.shown(span).start as usize,
        )
    }
}

pub(crate) fn render_with(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    let mut rendered = match &panic.cause {
        FailureCause::ResourceLimit(limit) => format!("{limit}\n"),
        _ => format!("panic: {}\n", panic.message),
    };
    writeln!(rendered, "  --> {}", failure_location(panic, units))
        .expect("a String accepts every write");
    // A runaway recursion repeats one frame, so only the two ends print and the middle is counted.
    let frames: Vec<&StackEntry> = panic.stack.iter().rev().collect();
    let frame = |entry: &StackEntry, rendered: &mut String| {
        writeln!(
            rendered,
            "  in {} at {}",
            entry.name,
            units.locate(entry.module, entry.span)
        )
        .expect("a String accepts every write");
    };
    if frames.len() <= TRACE_ENDS * 2 + 1 {
        for entry in frames {
            frame(entry, &mut rendered);
        }
    } else {
        for entry in &frames[..TRACE_ENDS] {
            frame(entry, &mut rendered);
        }
        writeln!(
            rendered,
            "  ... {} more frames ...",
            frames.len() - TRACE_ENDS * 2
        )
        .expect("a String accepts every write");
        for entry in &frames[frames.len() - TRACE_ENDS..] {
            frame(entry, &mut rendered);
        }
    }
    for suppressed in suppressed_causes(panic) {
        render_one_suppressed(suppressed, units, &mut rendered);
    }
    rendered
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

pub(crate) fn suppressed_causes(panic: &Panic) -> impl Iterator<Item = &Panic> {
    let mut pending = panic.suppressed.iter().rev().collect::<Vec<_>>();
    std::iter::from_fn(move || {
        let failure = pending.pop()?;
        pending.extend(failure.suppressed.iter().rev());
        Some(failure)
    })
}

fn render_suppressed(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    let mut rendered = String::new();
    for suppressed in suppressed_causes(panic) {
        if let Some(code) = suppressed.cause.termination() {
            writeln!(
                rendered,
                "suppressed exit({code})\n  --> {}",
                units.locate(suppressed.module, suppressed.span)
            )
            .expect("a String accepts every write");
        } else if !suppressed.cause.is_cancellation() {
            render_one_suppressed(suppressed, units, &mut rendered);
        }
    }
    rendered
}

pub(crate) fn failure_location(panic: &Panic, units: &(impl Locate + ?Sized)) -> String {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => match limit.site {
            FailureSite::HostEntry => "host entry (source caller unavailable)".to_string(),
            FailureSite::Source { module, span } => units.locate(module, span),
        },
        _ => units.locate(panic.module, panic.span),
    }
}

fn position(path: &str, source: &str, start: usize) -> String {
    let head = &source[..start];
    let line_ends =
        head.matches('\n').count() + head.matches('\r').count() - head.matches("\r\n").count();
    let line_start = head.rfind(['\n', '\r']).map_or(0, |end| end + 1);
    let column = head[line_start..].chars().count() + 1;
    format!("{path}:{}:{column}", line_ends + 1)
}

fn render_one_suppressed(panic: &Panic, units: &(impl Locate + ?Sized), rendered: &mut String) {
    match &panic.cause {
        FailureCause::ResourceLimit(limit) => writeln!(rendered, "suppressed {limit}"),
        FailureCause::ComponentTrap(fault) => writeln!(rendered, "suppressed {fault}"),
        _ => writeln!(rendered, "suppressed panic: {}", panic.message),
    }
    .expect("a String accepts every write");
    writeln!(rendered, "  --> {}", failure_location(panic, units))
        .expect("a String accepts every write");
}
