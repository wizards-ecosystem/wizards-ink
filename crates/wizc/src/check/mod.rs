mod const_graph;
mod determinism;
pub mod effect_check;
pub mod effects;
mod entry;
pub mod escape;
pub mod exhaust;
pub(crate) mod hole_fits;
pub mod infer;
pub mod inhabited;
pub mod linear;
mod module_names;
mod naming;
mod standalone;
pub mod traits;
mod transaction;
pub mod types;
pub mod world;

#[cfg(test)]
mod binding_tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::ast;
use crate::compiler_control::materialize::{Budget, copy_text, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::diagnostics::{Diagnostic, Severity};
use const_graph::ConstGraph;
use types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use world::World;

/// What a launch hands `main`. The checker decides it; everyone else reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MainAbi {
    Ambient,
    RootCaps,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MainEntry {
    pub function: FnId,
    pub abi: MainAbi,
}

/// A whole checked program: the entry module plus everything it imports.
#[derive(Debug)]
pub struct Checked {
    pub(crate) world: World,
    pub(crate) module_tables: Vec<ModuleTables>,
    pub(crate) const_tys: Vec<Ty>,
    pub(crate) effects: effect_check::EffectAnalysis,
    pub(crate) entry: ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    execution_identity: Arc<()>,
}

#[derive(Debug)]
pub(crate) struct ExecutionModule {
    pub name: String,
    pub path: String,
    pub source: String,
    pub ast: AstIdentity,
    pub assembly: Arc<crate::project::AnalysisIdentity>,
    pub is_prelude: bool,
    pub has_syntax_errors: bool,
}

pub(crate) struct AstIdentity(pub usize);

impl std::fmt::Debug for AstIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("<bound AST>")
    }
}

impl Checked {
    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn module_tables(&self) -> &[ModuleTables] {
        &self.module_tables
    }

    pub fn effects(&self) -> &effect_check::EffectAnalysis {
        &self.effects
    }

    pub fn entry(&self) -> ModuleId {
        self.entry
    }

    pub fn tables(&self, module: ModuleId) -> &ModuleTables {
        // User modules start after the 4 std entries; tables are indexed from there.
        &self.module_tables[module.0 as usize - crate::check::world::STD_MODULES]
    }

    /// The entry point, if one checked. A rejected signature has no ABI to guess.
    pub fn main_entry(&self) -> Option<MainEntry> {
        self.main
    }

    /// The entry module's `fn main`, if it has one.
    pub fn main_fn(&self) -> Option<crate::check::types::FnId> {
        self.main.map(|entry| entry.function)
    }

    pub fn has_errors(&self) -> bool {
        self.module_tables
            .iter()
            .any(|t| t.diagnostics.iter().any(|d| d.severity == Severity::Error))
    }

    pub(crate) fn bind_execution_modules(
        &mut self,
        budget: &dyn Budget,
        modules: &[crate::project::ModuleData],
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if modules.len() != self.module_tables.len() {
            return Ok(());
        }
        let mut bound = Vec::new();
        reserve_vec(budget, &mut bound, &mut 0, modules.len())?;
        for module in modules {
            budget.work(1)?;
            budget.nodes(1)?;
            budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
            let name = copy_text(budget, &module.name)?;
            let path = copy_text(budget, &module.path)?;
            let source = copy_text(budget, &module.source)?;
            let mut has_syntax_errors = false;
            for diagnostic in module.syntax_diagnostics_with_budget(budget)? {
                budget.work(1)?;
                if diagnostic.severity == Severity::Error {
                    has_syntax_errors = true;
                    break;
                }
            }
            bound.push(ExecutionModule {
                name,
                path,
                source,
                ast: AstIdentity(std::ptr::from_ref(&module.lowered.module) as usize),
                assembly: Arc::clone(module.execution_identity()),
                is_prelude: module.is_prelude(),
                has_syntax_errors,
            });
        }
        budget.poll()?;
        self.execution_modules = Some(bound);
        Ok(())
    }

    pub(crate) fn execution_modules(&self) -> Option<&[ExecutionModule]> {
        self.execution_modules.as_deref()
    }

    pub(crate) fn execution_identity(&self) -> &Arc<()> {
        &self.execution_identity
    }

    pub(crate) fn const_plan(
        &self,
        target: ConstId,
        mut resolved: impl FnMut(ConstId) -> bool,
    ) -> Vec<ConstId> {
        let mut seen = HashSet::from([target]);
        let mut stack = vec![(target, 0usize)];
        let mut order = Vec::new();
        while let Some((current, next)) = stack.last_mut() {
            if let Some(dependency) = self.const_graph.deps[current.0 as usize].get(*next) {
                *next += 1;
                if seen.insert(*dependency) && !resolved(*dependency) {
                    stack.push((*dependency, 0));
                }
                continue;
            }
            let (finished, _) = stack.pop().expect("a constant plan frame");
            order.push(finished);
        }
        order
    }
}

/// Everything the interpreter needs to run one module's bodies without
/// re-resolving names or types.
#[derive(Debug, Default, PartialEq)]
pub struct ModuleTables {
    pub diagnostics: Vec<Diagnostic>,
    pub name_res: HashMap<ast::ExprId, NameRes>,
    pub(crate) storage_roots: HashMap<ast::ExprId, StorageRoot>,
    pub call_res: HashMap<ast::ExprId, CallRes>,
    pub call_type_args: HashMap<ast::ExprId, Vec<types::Ty>>,
    pub field_res: HashMap<ast::ExprId, u32>,
    pub index_kind: HashMap<ast::ExprId, IndexKind>,
    pub pat_res: HashMap<ast::PatId, PatRes>,
    pub iter_slots: HashMap<ast::ExprId, u32>,
    pub bodies: HashMap<ast::ExprId, BodyInfo>,
    pub closures: HashMap<ast::ExprId, ClosureInfo>,
    /// For `?.` field/method exprs: the member already produces an Option, so
    /// the chain result is not wrapped again (Swift's flattening rule).
    pub opt_flatten: HashMap<ast::ExprId, bool>,
    /// Expressions of type `Float`. Arithmetic opcodes are chosen by static
    /// type, so a backend that compiles rather than walks needs to know.
    pub float_exprs: HashSet<ast::ExprId>,
    /// Expressions whose type lacks `Copy`.
    pub linear_exprs: HashMap<ast::ExprId, types::Ty>,
    /// Frame slots that own linear expression results while an enclosing
    /// expression is still being evaluated.
    pub linear_temps: HashMap<ast::ExprId, u32>,
    /// Pattern positions whose type lacks `Copy`.
    pub linear_pats: HashMap<ast::PatId, types::Ty>,
    /// What each scope exit closes on its way out ([linear::Drops]).
    pub drops: linear::Drops,
    /// What a panic at each expression leaves live in its current frame.
    pub unwind_drops: linear::Drops,
    /// Caller ownership after explicit argument evaluation, before transfer.
    pub pre_call_drops: HashMap<ast::ExprId, Vec<linear::Drop>>,
    /// Every binding the module introduces, with the range it is visible
    /// over — what a query needs to answer "what is in scope here".
    pub bindings: Vec<Binding>,
    /// Every `???` in the module, and the type that belongs there.
    pub holes: Vec<Hole>,
    /// The resolved type of every expression and every pattern binding, so a
    /// tool never re-derives one.
    pub expr_tys: HashMap<ast::ExprId, types::Ty>,
    pub pat_tys: HashMap<ast::PatId, types::Ty>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct StorageRoot {
    pub body: ast::ExprId,
    pub slot: u32,
}

/// A `???`: a place the program does not fill in yet, and the type that
/// belongs there ([docs/design/compiler-architecture.md]).
#[derive(Clone, Debug, PartialEq)]
pub struct Hole {
    pub expr: ast::ExprId,
    pub span: crate::span::Span,
    pub ty: types::Ty,
}

/// One name a body introduces: a `let`, a `var`, a parameter, or a pattern
/// binding, with the source range it can be named over.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: String,
    pub ty: types::Ty,
    /// Where the name itself is written.
    pub decl: crate::span::Span,
    /// Where it becomes nameable: after its own `let`, so a binding is not in
    /// scope inside its own initializer.
    pub visible_from: u32,
    /// The scope it belongs to: a block, a match arm, a loop body, a whole
    /// function.
    pub over: crate::span::Span,
    /// Whether it can be assigned: a `var`, or an `inout` parameter.
    pub assignable: bool,
    pub is_param: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameRes {
    Local(u32),
    Capture(u32),
    Const(ConstId),
    Fn(FnId),
    Builtin(types::BuiltinId),
    Variant(EnumId, u32),
    StructCtor(StructId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallRes {
    pub target: CallTarget,
    /// One entry per callee parameter, in parameter order.
    pub args: Vec<ArgSource>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallTarget {
    Fn(FnId),
    Builtin(types::BuiltinId),
    StructCtor(StructId),
    Variant(EnumId, u32),
    /// The callee expression evaluates to a function value.
    Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgSource {
    Receiver,
    Given(u32),
    Default(ast::ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IndexKind {
    ListIndex,
    ListSlice,
    MapKey,
}

/// What an index projection names as a place, and whether it went through a map
/// entry. Read by the checker and the query API, so the two cannot disagree.
/// An index the checker never classified is not a place.
pub fn index_projection(base: &Ty, kind: Option<IndexKind>) -> Option<(Ty, bool)> {
    index_projection_target(base, kind).map(|(ty, through_map)| (ty.clone(), through_map))
}

pub(crate) fn index_projection_in(
    budget: &dyn Budget,
    base: &Ty,
    kind: Option<IndexKind>,
) -> Result<Option<(Ty, bool)>, CompilerError> {
    budget.work(1)?;
    let Some((ty, through_map)) = index_projection_target(base, kind) else {
        return Ok(None);
    };
    budget.nodes(1)?;
    Ok(Some((ty.copy_in(budget)?, through_map)))
}

fn index_projection_target(base: &Ty, kind: Option<IndexKind>) -> Option<(&Ty, bool)> {
    match (base, kind?) {
        (Ty::List(element), IndexKind::ListIndex) => Some((element, false)),
        (Ty::List(_), IndexKind::ListSlice) => Some((base, false)),
        (Ty::Map(_, value), IndexKind::MapKey) => Some((value, true)),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatRes {
    Binding(u32),
    Variant {
        enm: EnumId,
        variant: u32,
    },
    Struct {
        id: StructId,
        fields: Vec<(u32, ast::PatId)>,
    },
}

/// Frame layout for one body (function, test, or closure).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyInfo {
    pub slots: u32,
    pub slot_tys: Vec<types::Ty>,
    /// Lexical bounds, inherited by closures in this body.
    pub param_bounds: Vec<traits::TraitSet>,
    /// Slots shared with non-escaping closures live in reference cells.
    pub cells: HashSet<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClosureInfo {
    pub escaping: bool,
    pub captures: Vec<CaptureSource>,
    pub capture_cells: HashSet<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureSource {
    Local(u32),
    Capture(u32),
}

/// Checks a loaded program. `modules` come in dependency-safe order with the
/// entry last is not required — imports are resolved by name.
/// Checks a program, which always includes the prelude.
///
/// The prelude goes last, so every module a caller passed keeps its id and its
/// place in the tables. A caller that runs the program has to carry the
/// prelude in its own module list too, so the bodies are there to execute
/// ([`crate::project::with_prelude`]).
pub fn check_program(
    modules: &[(String, &ast::Module)],
    entry: usize,
) -> Result<Checked, CompilerError> {
    standalone::check(modules, entry, CompilerProfile::default())
}

pub(crate) fn check_program_with_prelude(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    prelude: &ast::Module,
) -> Result<Checked, CompilerError> {
    let mut all = Vec::new();
    let required = modules
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, &mut all, &mut 0, required)?;
    for (name, module) in modules {
        budget.work(1)?;
        budget.nodes(1)?;
        all.push((copy_text(budget, name)?, *module));
    }
    let prelude_index = all.len();
    budget.work(1)?;
    budget.nodes(1)?;
    all.push((copy_text(budget, crate::project::PRELUDE)?, prelude));
    check_all(budget, &all, entry, prelude_index)
}

pub(crate) fn check_loaded_program(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    prelude_index: usize,
) -> Result<Checked, CompilerError> {
    check_all(budget, modules, entry, prelude_index)
}

fn check_all(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    prelude_index: usize,
) -> Result<Checked, CompilerError> {
    budget.work(1)?;
    if prelude_index >= modules.len() {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let mut world = World::new_in(budget)?;
    let mut module_diags = Vec::new();
    reserve_vec(budget, &mut module_diags, &mut 0, modules.len())?;
    let mut table_storage = Vec::new();
    reserve_vec(budget, &mut table_storage, &mut 0, modules.len())?;
    let mut ids = Vec::new();
    reserve_vec(budget, &mut ids, &mut 0, modules.len())?;

    for (name, module) in modules {
        budget.work(1)?;
        budget.nodes(2)?;
        let (mut diags, capacity) = naming::check_module(budget, module)?;
        let storage = infer::TableStorage::with_diagnostics(capacity);
        ids.push(world.register_module_in(budget, name, module, &mut diags, &storage)?);
        module_diags.push(diags);
        table_storage.push(storage);
    }
    let by_name = module_names::index(budget, modules, &ids)?;
    for ((((_, module), id), diags), storage) in modules
        .iter()
        .zip(&ids)
        .zip(&mut module_diags)
        .zip(&table_storage)
    {
        world.resolve_imports_in(budget, *id, module, &by_name, diags, storage)?;
    }
    let mut signature_checks = Vec::with_capacity(modules.len());
    for (((_, module), id), diags) in modules.iter().zip(&ids).zip(&mut module_diags) {
        signature_checks.push(world.lower_signatures(budget, *id, module, diags)?);
    }
    world.refresh_resource_shapes_in(budget)?;
    for ((checks, module_id), diags) in signature_checks
        .into_iter()
        .zip(&ids)
        .zip(&mut module_diags)
    {
        world.validate_signature_types(*module_id, checks, diags);
    }
    world.validate_opaque_copy_contracts(&mut module_diags);
    // Whether two functions under one name can be told apart is a question
    // about their first parameters, so it is asked once those exist.
    for (id, diags) in ids.iter().zip(&mut module_diags) {
        world.check_overloads(*id, diags);
        world.check_public_signatures(*id, diags);
    }

    world.publish_prelude(ids[prelude_index]);

    world.resolve_resource_cleanups(&mut module_diags);
    inhabited::check_in(budget, &world, &mut module_diags, &table_storage)?;

    let mut tables: Vec<ModuleTables> = module_diags
        .into_iter()
        .map(|diagnostics| ModuleTables {
            diagnostics,
            ..ModuleTables::default()
        })
        .collect();

    let module_of = |id: ModuleId| -> &ast::Module {
        modules[id.0 as usize - crate::check::world::STD_MODULES].1
    };
    let table_index = |id: ModuleId| id.0 as usize - crate::check::world::STD_MODULES;

    // Consts first, in dependency order: their types feed everything else.
    let const_graph = const_graph::check(budget, &world, modules, &mut tables, &table_storage)?;
    let mut const_tys = vec![Ty::Error; world.consts.len()];
    for id in &const_graph.order {
        let i = id.0 as usize;
        let info = &world.consts[i];
        let (module_id, value) = (info.module, info.value);
        let ast = module_of(module_id);
        let table = table_index(module_id);
        let (ty, checked_table) = infer::check_const_body_in(
            budget,
            &world,
            module_id,
            ast,
            ConstId(i as u32),
            value,
            &const_tys,
            std::mem::take(&mut tables[table]),
            &mut table_storage[table],
        )?;
        tables[table] = checked_table;
        const_tys[i] = ty;
        // A module-level binding lives forever and may be read repeatedly.
        if world.is_linear_in(budget, module_id, &const_tys[i], &[])? {
            budget.work(1)?;
            let info = &world.consts[i];
            let table = table_index(info.module);
            entry::linear_constant(
                budget,
                info.span,
                &info.name,
                &mut tables[table],
                &table_storage[table],
            )?;
        }
    }
    for i in 0..world.fns.len() {
        let module_id = world.fns[i].module;
        let ast = module_of(module_id);
        let table = table_index(module_id);
        tables[table] = infer::check_fn_body_in(
            budget,
            &world,
            module_id,
            ast,
            FnId(i as u32),
            &const_tys,
            std::mem::take(&mut tables[table]),
            &mut table_storage[table],
        )?;
    }
    for i in 0..world.tests.len() {
        let module_id = world.tests[i].module;
        let ast = module_of(module_id);
        let table = table_index(module_id);
        tables[table] = infer::check_test_body_in(
            budget,
            &world,
            module_id,
            ast,
            i,
            &const_tys,
            std::mem::take(&mut tables[table]),
            &mut table_storage[table],
        )?;
    }

    let entry_index = if entry < ids.len() { entry } else { 0 };
    let entry_id = ids[entry_index];
    let mut main = None;
    if entry >= ids.len() {
        entry::invalid(
            budget,
            entry,
            ids.len(),
            &mut tables[entry_index],
            &table_storage[entry_index],
        )?;
    } else {
        main = entry::validate(
            budget,
            &world,
            entry_id,
            &mut tables[entry_index],
            &table_storage[entry_index],
        )?;
    }

    // Effects read the resolution tables, so they are only meaningful once
    // names and types check out; running them over a broken program would
    // report effects nobody wrote. The gate is on *errors*: a warning must
    // never silently switch effect checking off.
    if sound(budget, &tables)? {
        linear::check(&world, modules, &mut tables);
    }
    // Effects are inferred whatever else went wrong. Skipping the analysis on
    // a program that does not check made `wzi effects` and `wzi capabilities`
    // report `pure` and `nothing` for a program that reads files and prints —
    // an understatement, which is the dangerous direction for a manifest, and
    // the wall a marked calculus rules out
    // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    //
    // What an unresolved call costs is honest and bounded: its effects are
    // unknown, so anything past it is missing. `authority::unsoundness` says
    // so on any program whose errors are not merely about a clause.
    let report = sound(budget, &tables)?;
    let effects =
        effect_check::check(budget, &world, modules, &mut tables, &table_storage, report)?;
    if report {
        determinism::check(&world, modules, &mut tables, &effects);
    }

    budget.work(1)?;
    budget.nodes(2)?;
    budget.poll()?;
    Ok(Checked {
        world,
        module_tables: tables,
        const_tys,
        effects,
        entry: entry_id,
        main,
        const_graph,
        execution_modules: None,
        execution_identity: Arc::new(()),
    })
}

fn sound(budget: &dyn Budget, tables: &[ModuleTables]) -> Result<bool, CompilerError> {
    budget.work(1)?;
    for table in tables {
        budget.work(1)?;
        for diagnostic in &table.diagnostics {
            budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                budget.poll()?;
                return Ok(false);
            }
        }
    }
    budget.poll()?;
    Ok(true)
}

#[cfg(test)]
mod control_tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

    fn control(work: u64) -> CompilerControl {
        CompilerControl::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn pass_gating_visits_warning_prefixes_and_stops_at_the_first_error() {
        let mut tables = vec![ModuleTables::default(), ModuleTables::default()];
        tables[0].diagnostics.push(Diagnostic {
            code: "test",
            severity: Severity::Warning,
            message: String::new(),
            span: crate::span::Span::new(0, 0),
            labels: Vec::new(),
            fixits: Vec::new(),
        });
        tables[0]
            .diagnostics
            .push(Diagnostic::error("test", crate::span::Span::new(0, 0), ""));
        let exact = control(4);
        assert!(!sound(&exact, &tables).unwrap());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 4,
                ..CompilerUsage::default()
            }
        );
        let stopped = control(3);
        let error = sound(&stopped, &tables).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(stopped.try_publish(), Err(error));
        tables[0].diagnostics.pop();
        let exact = control(4);
        assert!(sound(&exact, &tables).unwrap());
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 4,
                ..CompilerUsage::default()
            }
        );
    }

    #[test]
    fn even_an_empty_pass_gate_preserves_cancellation() {
        let exact = control(1);
        assert!(sound(&exact, &[]).unwrap());
        let stopped = control(1);
        assert!(stopped.cancel_handle().cancel());
        assert_eq!(sound(&stopped, &[]), Err(CompilerError::Cancelled));
        assert_eq!(stopped.usage(), CompilerUsage::default());
    }
}
