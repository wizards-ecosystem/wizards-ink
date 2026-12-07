pub mod builtins;
pub mod eval;
mod failure;
pub(super) mod heap;
mod key;
pub mod value;

use std::fmt::{self, Write as _};
use std::io::Write;

use crate::ast;
use crate::authority::Launch;
use crate::check::types::{BuiltinId, FnId, ModuleId, StructId};
use crate::check::world::World;
use crate::check::{Checked, MainAbi, MainEntry};
use crate::execution::{
    ConfigurationError, ExecutionProfile, FailureCause, FailureSite, ResourceLimit,
};
use crate::span::Span;

use eval::{Interp, Signal};
use value::{Value, WzList};
pub(crate) use wizir::run_world::BuiltinDeclaration;
pub use wizir::run_world::{Locations, RunDomains, RunEnum, RunFn, RunStruct, RunWorld};

/// What the tree-walker says when it meets something only the VM implements.
pub const VM_ONLY: &str = "structured concurrency needs the bytecode VM";
pub const COMPONENT_VM_ONLY: &str = "a component runs only on the bytecode VM";
pub const NATIVE_VM_ONLY: &str = "a native binding runs only on the bytecode VM";
pub const DOMAIN_VM_ONLY: &str = "a graph domain's slots are reached only on the bytecode VM";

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

impl From<wizir::verify::InvalidBytecode> for ExecutionError {
    fn from(error: wizir::verify::InvalidBytecode) -> Self {
        Self::InvalidBytecode {
            body: error.body,
            pc: error.pc,
            invariant: error.invariant,
        }
    }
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
            Self::InvalidBytecode { body, pc, invariant } => fmt::Display::fmt(
                &wizir::verify::InvalidBytecode {
                    body: *body,
                    pc: *pc,
                    invariant,
                },
                formatter,
            ),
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
    /// The node the tree-walker's current frame fails at; the bytecode machine plans by instruction instead.
    pub(super) unwind_site: Option<ast::Site>,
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
            unwind_site: None,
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
    pub name: std::sync::Arc<str>,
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

    /// A failure of one line, ended as every rendered failure is.
    pub(super) fn failed(mut line: String) -> Self {
        line.push('\n');
        Self {
            failure: Some(line),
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
        return finished(driver, RunOutcome::failed(format!("error: {error}")));
    }
    let entry = checked.entry;
    let Some(main) = checked.main_entry() else {
        return finished(
            driver,
            RunOutcome::failed(format!(
                "error: `{}` has no `fn main()`",
                unit_of(units, entry).path
            )),
        );
    };
    let result = Interp::with_profile(checked, units, driver, profile).map(|mut interp| {
        let args = entry_args(checked.world.caps, main, launch);
        interp.call_named_fn_with(main.function, args)
    });
    let result = match result {
        Ok(result) => result,
        Err(ExecutionError::Configuration(error)) => {
            return finished(driver, RunOutcome::configuration_refusal(error));
        }
        Err(_) => unreachable!("the interpreter constructor only validates the driver profile"),
    }
    .map_err(|signal| match *signal {
        Signal::Panic(panic) => Box::new(panic),
        _ => unreachable!("only panics escape a top-level call"),
    });
    main_outcome(
        result,
        &run_world(&checked.world),
        units,
        driver,
        main.function,
    )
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
        Value::new_tuple([
            Value::str(bound.effect.clone()),
            Value::str(bound.target.clone()),
        ])
    });
    Value::new_struct(
        caps,
        [
            Value::List(WzList::from_values(granted)),
            Value::List(WzList::from_values(bounds)),
        ],
    )
}

pub(super) fn main_outcome(
    result: Result<Value, Box<Panic>>,
    world: &RunWorld,
    units: &(impl Locate + ?Sized),
    driver: &mut dyn crate::runtime::RuntimeDriver,
    main: FnId,
) -> RunOutcome {
    let outcome = match result {
        Ok(Value::Enum(payload)) if payload.id() == world.result.0 && payload.variant() == 1 => {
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
                RunOutcome {
                    failure: Some(render_with(&panic, units)),
                    failure_detail: Some(*panic),
                    ..RunOutcome::exited(1)
                }
            }
        }
    };
    match driver.finish() {
        Err(_) if outcome.code == 0 => {
            let entry = &world.fns[main.0 as usize];
            let mut failed = Panic::new(
                builtins::STDOUT_FAILED.to_string(),
                FailureCause::Panic,
                entry.module,
                entry.span,
                Vec::new(),
            );
            failed.suppressed.extend(outcome.failure_detail);
            let flush = format!("panic: {}\n", builtins::STDOUT_FAILED);
            RunOutcome {
                code: 1,
                failure: Some(outcome.failure.unwrap_or_default() + &flush),
                failure_detail: Some(failed),
                ..outcome
            }
        }
        _ => outcome,
    }
}

/// A run that failed before its entry returned: the driver finishes, and a failed final flush adds nothing to a
/// failure already reported with status 1.
pub(super) fn finished(
    driver: &mut dyn crate::runtime::RuntimeDriver,
    outcome: RunOutcome,
) -> RunOutcome {
    let _ = driver.finish();
    outcome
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
        position(&unit.path, unit.source, span.start as usize)
    }
}

/// Each module shown by a path that does not depend on where the project is checked out:
/// a relative path as given, an absolute one relative to the entry's project, and a module
/// outside that project by its package-qualified name.
pub(crate) fn locations(units: &[ModuleUnit<'_>], entry: usize) -> Locations {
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
    Locations::from_parts(
        units
            .iter()
            .map(|unit| (shown(unit), unit.source.to_string()))
            .collect(),
    )
}

/// The world for code whose builtin ids are the world's.
pub(crate) fn run_world(world: &World) -> RunWorld {
    compiled_world(
        world,
        (0..world.builtins.len() as u32)
            .map(|index| BuiltinDeclaration {
                id: BuiltinId(index),
                row: world.builtin(BuiltinId(index)).written,
            })
            .collect(),
        world.fns.iter().map(run_fn).collect(),
    )
}

/// The world of a compiled program: its builtins and its functions, each a checked function.
pub(crate) fn compiled_world(
    world: &World,
    builtins: Vec<BuiltinDeclaration>,
    fns: Vec<RunFn>,
) -> RunWorld {
    let mut run = RunWorld {
        modules: world
            .modules
            .iter()
            .map(|module| module.name.clone())
            .collect(),
        structs: world
            .structs
            .iter()
            .map(|info| RunStruct {
                name: info.name.clone(),
                fields: info.fields.iter().map(|(name, _)| name.clone()).collect(),
                close: if info.resource { info.close } else { None },
            })
            .collect(),
        enums: world
            .enums
            .iter()
            .map(|info| RunEnum {
                name: info.name.clone(),
                variants: info.variants.iter().map(|(name, _)| name.clone()).collect(),
                labels: info.labels.clone(),
            })
            .collect(),
        fns,
        builtins,
        range: world.range,
        caps: world.caps,
        utf8_error: world.utf8_error,
        option: world.option,
        result: world.result,
        parse_error: world.parse_error,
        fs_error: world.fs_error,
        desc: world.desc,
        fault_kind: world.fault_kind,
        domains: world.domains.map(|domains| RunDomains {
            arena: domains.arena,
            graph: domains.graph,
        }),
        fn_sites: std::collections::HashMap::new(),
    };
    assert!(
        run.index_sites(),
        "the checker gives every function its own site"
    );
    run
}

pub(crate) fn run_fn(info: &crate::check::world::FnInfo) -> RunFn {
    RunFn {
        name: info.name.clone(),
        module: info.module,
        site: info.site,
        span: info.span,
    }
}

pub(crate) fn domain_layout(world: &RunWorld) -> Option<heap::DomainLayout> {
    let arena = world.domains?.arena;
    let values = world
        .structs
        .get(arena.0 as usize)?
        .fields
        .iter()
        .position(|field| field == "values")?;
    Some(heap::DomainLayout {
        arena: arena.0,
        values,
    })
}

impl Locate for Locations {
    fn locate(&self, module: ModuleId, span: Span) -> String {
        let (path, source) = self
            .module(module)
            .expect("every module the checker saw is in the program's locations");
        position(path, source, span.start as usize)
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
