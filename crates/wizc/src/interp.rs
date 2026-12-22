use crate::ast;
use crate::check::Checked;
use crate::check::world::World;
use wizir::ids::ModuleId;
use wizir::span::Span;

use wizexec::interp::report::{Locate, position, render_with};
use wizexec::interp::{ExecutionError, Panic, RunOutcome};
use wizir::run_world::{Locations, RunDomains, RunEnum, RunFn, RunStruct, RunWorld};

/// The seed a test runs on ([ADR-0030]).
pub const TEST_SEED: u64 = 0x5EED_0000_0000_0001;

/// One loaded module: name, on-disk path, source, and lowered AST.
#[derive(Debug)]
pub struct ModuleUnit<'source> {
    pub name: String,
    pub path: String,
    pub source: &'source str,
    pub ast: &'source ast::Module,
    assembly: &'source std::sync::Arc<crate::project::AnalysisIdentity>,
}

impl wizexec::interp::LoadedModule for ModuleUnit<'_> {
    fn name(&self) -> &str {
        &self.name
    }

    fn path(&self) -> &str {
        &self.path
    }

    fn source(&self) -> &str {
        self.source
    }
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

pub use wizvm::testing::{TestOutcome, TestRun};

pub(super) fn production_result(outcome: RunOutcome, stderr: &[u8]) -> Result<(), String> {
    match (outcome.code, outcome.entry_error, outcome.failure) {
        (0, None, None) => Ok(()),
        (_, _, Some(failure)) => Err(failure),
        (_, Some(error), None) => Err(error),
        (_, None, None) if !stderr.is_empty() => Err(String::from_utf8_lossy(stderr).into_owned()),
        (code, None, None) => Err(format!("process exited with code {code}")),
    }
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
        .checked_sub(wizir::language::std_modules())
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

pub fn render_panic(panic: &Panic, units: &[ModuleUnit<'_>]) -> String {
    render_with(panic, &Units(units))
}

/// Loaded modules as a failure locates them: by the path each was read from.
pub(crate) struct Units<'units, 'source>(pub(crate) &'units [ModuleUnit<'source>]);

impl Locate for Units<'_, '_> {
    fn locate(&self, module: ModuleId, span: Span) -> String {
        let unit = unit_of(self.0, module);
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

/// The world of a compiled program, each declaration's field types in `types`; the compiler adds its
/// builtins and functions as it reaches them.
pub(crate) fn compiled_world(world: &World, types: &mut wizir::code::Types) -> RunWorld {
    let mut declared = |ty: &crate::check::types::Ty| crate::vm::intern_type(types, ty);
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
                generics: info.generics,
                fields: info.fields.iter().map(|(name, _)| name.clone()).collect(),
                field_types: info.fields.iter().map(|(_, ty)| declared(ty)).collect(),
                close: if info.resource { info.close } else { None },
            })
            .collect(),
        enums: world
            .enums
            .iter()
            .map(|info| RunEnum {
                name: info.name.clone(),
                generics: info.generics,
                variants: info.variants.iter().map(|(name, _)| name.clone()).collect(),
                payloads: info
                    .variants
                    .iter()
                    .map(|(_, payload)| payload.iter().map(&mut declared).collect())
                    .collect(),
                labels: info.labels.clone(),
            })
            .collect(),
        fns: Vec::new(),
        builtins: Vec::new(),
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
        instance: 0,
        span: info.span,
    }
}

fn unit_of<'units>(
    units: &'units [ModuleUnit<'units>],
    module: ModuleId,
) -> &'units ModuleUnit<'units> {
    let index = module.0 as usize - wizir::language::std_modules();
    units.get(index).unwrap_or_else(|| {
        panic!(
            "every module the checker saw needs a unit to run: assemble the program with `project::with_prelude`"
        )
    })
}
