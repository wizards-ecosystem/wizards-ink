mod assembly;
mod const_graph;
mod copy_variants;
mod definitions;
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
mod output;
mod replacement;
pub use copy_variants::Decline;
pub(crate) use copy_variants::Ownership;
pub(crate) use output::{
    FilenameDiagnostics, ModuleReferences, PreparedChecked, PreparedTemporaryChecked, ReadyChecked,
};
mod standalone;
pub mod traits;
mod transaction;
pub mod types;
pub mod world;

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod interfaces;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use crate::ast;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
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
    pub(crate) world: Arc<World>,
    pub(crate) module_tables: Vec<ModuleTables>,
    pub(crate) const_tys: Vec<Ty>,
    pub(crate) effects: effect_check::EffectAnalysis,
    pub(crate) entry: ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    replacement_plan: Option<replacement::Plan>,
    copy_plan: Option<copy_variants::Plan>,
    execution_identity: Arc<()>,
}

#[derive(Debug)]
pub(crate) struct ExecutionModule {
    pub name: String,
    pub path: String,
    pub source: String,
    pub ast: AstIdentity,
    pub assembly: Weak<crate::project::AnalysisIdentity>,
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

    pub(crate) fn execution_modules(&self) -> Option<&[ExecutionModule]> {
        self.execution_modules.as_deref()
    }

    pub(crate) fn execution_identity(&self) -> &Arc<()> {
        &self.execution_identity
    }

    pub(crate) fn replacement_read(
        &self,
        module: ModuleId,
        body: ast::ExprId,
        read: ast::ExprId,
        slot: u32,
    ) -> bool {
        self.replacement_plan
            .as_ref()
            .is_some_and(|plan| plan.contains(module, body, read, slot))
    }

    /// The ownership plan a frame of `module` runs: the general one, or the
    /// Copy plan of the function named.
    pub(crate) fn ownership(&self, module: ModuleId, copy: Option<FnId>) -> Ownership<'_> {
        let tables = self.tables(module);
        match copy {
            Some(function) => self
                .copy_plan
                .as_ref()
                .expect("a Copy frame runs a published plan")
                .ownership(module, tables, function),
            None => Ownership::general(tables),
        }
    }

    /// A function's bounds with `Copy` on every parameter, when it has a Copy plan.
    pub(crate) fn copy_bounds(&self, function: FnId) -> Option<&[traits::TraitSet]> {
        self.copy_plan
            .as_ref()
            .and_then(|plan| plan.bounds(function))
    }

    /// The function bodies and calls that run the general plan for every
    /// instantiation, each with the reason: a function body that declined its
    /// Copy plan, a requirement call, or a call with `Copy` type arguments to
    /// a function that declined it. A cleanup's `close` is not a call site,
    /// so it has no entry.
    pub fn copy_declines(&self) -> impl Iterator<Item = (ModuleId, ast::ExprId, Decline)> + '_ {
        self.copy_plan.iter().flat_map(|plan| plan.declined())
    }

    /// The call sites among [`Self::copy_declines`].
    pub fn general_calls(&self) -> impl Iterator<Item = (ModuleId, ast::ExprId, Decline)> + '_ {
        self.copy_declines()
            .filter(|(_, _, reason)| matches!(reason, Decline::Requirement | Decline::Callee))
    }

    /// The function whose Copy plan covers `body`: its own, a parameter default's or a closure's.
    pub(crate) fn copy_owner(&self, module: ModuleId, body: ast::ExprId) -> Option<FnId> {
        self.copy_plan
            .as_ref()
            .and_then(|plan| plan.owner(module, body))
    }

    /// Forgets the Copy plans, so every frame runs the general plan: the control
    /// for a cost the Copy plans remove.
    #[cfg(test)]
    pub(crate) fn drop_copy_plan(&mut self) {
        self.copy_plan = None;
    }

    /// Whether this direct call enters its callee's Copy plan, from a frame
    /// running the general plan or its own function's Copy plan.
    pub(crate) fn copy_call(&self, module: ModuleId, call: ast::ExprId, from_copy: bool) -> bool {
        self.copy_plan
            .as_ref()
            .is_some_and(|plan| plan.copy_call(module, call, from_copy))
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
    pub marked_names: HashMap<ast::ExprId, MarkedName>,
    pub(crate) storage_roots: HashMap<ast::ExprId, StorageRoot>,
    pub call_res: HashMap<ast::ExprId, CallRes>,
    pub call_type_args: HashMap<ast::ExprId, Vec<types::Ty>>,
    /// For a call to a function with interface bounds, how the call's types
    /// meet each bound, one after another: the dictionaries the call passes
    /// are built from this.
    pub dictionaries: HashMap<ast::ExprId, Vec<world::Evidence>>,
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
    /// Caller ownership after explicit argument evaluation, before transfer,
    /// and on entry to a `scope`, before its body runs.
    pub pre_call_drops: HashMap<ast::ExprId, Vec<linear::Drop>>,
    /// Caller cleanup at each failed writeback in resolved parameter order.
    pub writeback_drops: HashMap<(ast::ExprId, u32), Vec<linear::Drop>>,
    /// Every binding the module introduces, with the range it is visible
    /// over: what a query needs to answer "what is in scope here".
    pub bindings: Vec<Binding>,
    /// Every `???` in the module, and the type that belongs there.
    pub holes: Vec<Hole>,
    /// For each function value that flows into a typed position, the row of
    /// that position: what the value's authority must fit.
    pub fn_flows: HashMap<ast::ExprId, types::Row>,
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
    /// The type text its warning and its run-time panic both say, when
    /// anything pinned it down.
    pub expected: Option<String>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkedName {
    pub declaration: crate::span::Span,
    pub boundary: crate::span::Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CallRes {
    pub inout_sources: Vec<InoutSource>,
    pub target: CallTarget,
    /// One entry per callee parameter, in parameter order.
    pub args: Vec<ArgSource>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InoutMode {
    Copy,
    Move,
}

#[derive(Clone, PartialEq, Debug)]
pub struct InoutSource {
    pub param: u32,
    pub mode: InoutMode,
    pub ty: Ty,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallTarget {
    Fn(FnId),
    Builtin(types::BuiltinId),
    StructCtor(StructId),
    /// `Type(..base, field: value)`: the fields sourced `Given(0)` come from
    /// the base, and the base value is the one the update writes into.
    StructUpdate(StructId),
    Variant(EnumId, u32),
    /// The callee expression evaluates to a function value.
    Value,
    /// A requirement called through an interface bound of the enclosing
    /// function, `bound` indexing its witnesses: the conforming type's
    /// implementation is what runs.
    Requirement {
        interface: types::InterfaceId,
        requirement: u32,
        bound: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgSource {
    Receiver,
    Given(u32),
    Default(ast::ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IndexKind {
    /// A position in a list or a `Bytes`.
    ListIndex,
    /// A range of a list or a `Bytes`.
    ListSlice,
    MapKey,
}

pub(crate) fn never_yields(tables: &ModuleTables, ast: &ast::Module, expr: ast::ExprId) -> bool {
    matches!(ast.expr(expr).kind, ast::ExprKind::Hole)
        || matches!(tables.expr_tys.get(&expr), Some(Ty::Never))
}

/// Whether `expr` never yields only because a hole's value reaches it, not by control flow.
pub(crate) fn unreached_by_hole(
    tables: &ModuleTables,
    ast: &ast::Module,
    expr: ast::ExprId,
) -> bool {
    use ast::ExprKind;
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &ast.expr(expr).kind {
            ExprKind::Hole | ExprKind::Name(_) => {}
            ExprKind::Block(block) => match block.tail {
                Some(tail) => pending.push(tail),
                None => return false,
            },
            ExprKind::If { cond, .. } if never_yields(tables, ast, *cond) => pending.push(*cond),
            ExprKind::If {
                then_branch,
                else_branch,
                ..
            } => pending.extend(
                std::iter::once(*then_branch)
                    .chain(*else_branch)
                    .filter(|&branch| never_yields(tables, ast, branch)),
            ),
            ExprKind::Match { scrutinee, .. } if never_yields(tables, ast, *scrutinee) => {
                pending.push(*scrutinee)
            }
            ExprKind::Match { arms, .. } => pending.extend(
                arms.iter()
                    .map(|arm| arm.body)
                    .filter(|&body| never_yields(tables, ast, body)),
            ),
            _ => {
                if tables.call_res.contains_key(&expr)
                    && matches!(tables.expr_tys.get(&expr), Some(Ty::Never))
                {
                    return false;
                }
                match diverging_operands(tables, ast, expr) {
                    Some(operands) => pending.push(*operands.last().expect("a diverging operand")),
                    None => return false,
                }
            }
        }
    }
    true
}

/// The operands `expr` evaluates, up to and including the first that diverges at any depth.
pub(crate) fn diverging_operands(
    tables: &ModuleTables,
    ast: &ast::Module,
    expr: ast::ExprId,
) -> Option<Vec<ast::ExprId>> {
    let mut operands = operands(tables, ast, expr)?;
    let last = operands
        .iter()
        .position(|&operand| diverges(tables, ast, operand))?;
    operands.truncate(last + 1);
    Some(operands)
}

/// Whether evaluating `expr` reaches, through operands at any depth, one that never yields.
pub(crate) fn diverges(tables: &ModuleTables, ast: &ast::Module, expr: ast::ExprId) -> bool {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if never_yields(tables, ast, expr) {
            return true;
        }
        pending.extend(operands(tables, ast, expr).into_iter().flatten());
    }
    false
}

/// The operands `expr` always evaluates before it uses their values, in order.
fn operands(
    tables: &ModuleTables,
    ast: &ast::Module,
    expr: ast::ExprId,
) -> Option<Vec<ast::ExprId>> {
    use ast::{BinOp, ExprKind};
    Some(match &ast.expr(expr).kind {
        ExprKind::Field { base, .. } if !tables.name_res.contains_key(&expr) => vec![*base],
        ExprKind::Index { base, index } => vec![*base, *index],
        ExprKind::Unary { operand, .. } => vec![*operand],
        ExprKind::Binary {
            op: BinOp::And | BinOp::Or | BinOp::OrElse,
            lhs,
            ..
        } => vec![*lhs],
        ExprKind::Binary { lhs, rhs, .. } => vec![*lhs, *rhs],
        ExprKind::MethodCall {
            base,
            optional: true,
            ..
        } => vec![*base],
        ExprKind::MethodCall { base, args, .. } => std::iter::once(*base)
            .chain(args.iter().map(|arg| arg.value))
            .collect(),
        ExprKind::Call { callee, args, .. } => {
            (!matches!(ast.expr(*callee).kind, ExprKind::Name(_))
                || never_yields(tables, ast, *callee))
            .then_some(*callee)
            .into_iter()
            .chain(args.iter().map(|arg| arg.value))
            .collect()
        }
        ExprKind::List(elems) | ExprKind::Tuple(elems) => elems.clone(),
        _ => return None,
    })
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
    let retirement = ty.retirement_work_in(budget)?;
    budget.work(retirement)?;
    budget.nodes(1)?;
    Ok(Some((ty.copy_in(budget)?, through_map)))
}

static BYTE: Ty = Ty::Fixed(crate::numeric::IntKind::U8);

fn index_projection_target(base: &Ty, kind: Option<IndexKind>) -> Option<(&Ty, bool)> {
    match (base, kind?) {
        (Ty::List(element), IndexKind::ListIndex) => Some((element, false)),
        (Ty::List(_) | Ty::Bytes, IndexKind::ListSlice) => Some((base, false)),
        (Ty::Bytes, IndexKind::ListIndex) => Some((&BYTE, false)),
        (Ty::Map(_, value), IndexKind::MapKey) => Some((value, true)),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatRes {
    Binding(u32),
    /// `fields` pairs each payload index with the pattern that matches it,
    /// for positional and labeled variants alike.
    Variant {
        enm: EnumId,
        variant: u32,
        fields: Vec<(u32, ast::PatId)>,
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
    /// A spawned body's linear captures and the slots they move into when its
    /// task starts.
    pub entry_captures: Vec<(u32, u32)>,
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
/// entry last is not required: imports are resolved by name.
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
) -> Result<PreparedChecked, CompilerError> {
    let mut all = ModuleReferences::new(budget)?;
    for (name, module) in modules {
        all.push(budget, name, module)?;
    }
    let prelude_index = all.as_slice().len();
    all.push(budget, crate::project::PRELUDE, prelude)?;
    let standard = StandardModules {
        prelude: prelude_index,
        json: None,
    };
    let result = check_all(budget, all.as_slice(), entry, standard, None);
    all.finish_checked(budget, result)
}

/// Where the standard sources sit among a program's modules.
#[derive(Clone, Copy)]
pub(crate) struct StandardModules {
    pub(crate) prelude: usize,
    pub(crate) json: Option<usize>,
}

pub(crate) fn check_loaded_program(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, None)
}

pub use definitions::{
    DeterminismResultIdentity, EffectResultIdentity, InferenceKind, InferenceResult,
    InferenceResultIdentity, LinearityResultIdentity, ReachResultIdentity, RetainedSemanticOwners,
    ShapeKind, ShapeResult, ShapeResultIdentity,
};
pub(crate) use definitions::{
    InferenceArchive, InferenceCounters, InferenceRequest, WorldReuse, with_inference_sources,
};

pub(crate) fn check_loaded_program_recording(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
    inference: &mut InferenceRequest<'_>,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, Some(inference))
}

fn check_all(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
    mut inference: Option<&mut InferenceRequest<'_>>,
) -> Result<PreparedChecked, CompilerError> {
    budget.work(1)?;
    let prelude_index = standard.prelude;
    if prelude_index >= modules.len() || standard.json.is_some_and(|json| json >= modules.len()) {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let checked_producer = output::prepare_checked(budget)?;
    let reused = match inference.as_ref().and_then(|v| v.previous_world.as_ref()) {
        Some(previous) => previous.prepare(budget, entry, standard)?,
        None => None,
    };
    let reuses_declarations = reused.is_some();
    let (world, mut tables, table_storage, ids) = if let Some(world) = reused {
        let mut tables = transaction::TransferredVec::new(budget)?;
        let mut storage = transaction::TransferredVec::new(budget)?;
        let mut ids = transaction::TransferredVec::new(budget)?;
        for index in 0..modules.len() {
            budget.work(1)?;
            tables.push(budget, output::module_table(budget)?)?;
            storage.push(budget, output::table_storage(budget)?)?;
            let id =
                u32::try_from(index + world::STD_MODULES).map_err(|_| budget.overflow_error())?;
            ids.push(
                budget,
                output::module_id(output::prepare_module_id(budget)?, ModuleId(id))?,
            )?;
        }
        (world, tables, storage, ids)
    } else {
        let mut world = World::new_in(budget)?;
        // Registration reads it: a conformance `std.json` writes is reached
        // through its conformance, not by name.
        world.json_module = standard
            .json
            .map(|json| {
                u32::try_from(json + world::STD_MODULES)
                    .map(ModuleId)
                    .map_err(|_| budget.overflow_error())
            })
            .transpose()?;
        let mut tables = transaction::TransferredVec::new(budget)?;
        let mut table_storage = transaction::TransferredVec::new(budget)?;
        let mut ids = transaction::TransferredVec::new(budget)?;

        for (name, module) in modules {
            budget.work(1)?;
            let staged_diags = naming::check_module(budget, module)?;
            let mut table = output::module_table(budget)?;
            let storage = output::table_storage(budget)?;
            let id_producer = output::prepare_module_id(budget)?;
            let id = world.register_module_after_naming_in(
                budget,
                name,
                module,
                &mut table.as_mut().diagnostics,
                storage.as_ref(),
                staged_diags,
            )?;
            let id = output::module_id(id_producer, id)?;
            tables.push(budget, table)?;
            table_storage.push(budget, storage)?;
            ids.push(budget, id)?;
        }
        // Every module's bounds may name the prelude's interfaces, and signature
        // lowering reads them before the prelude's functions are published.
        world.prelude_module = Some(ids.as_slice()[prelude_index]);
        let by_name = module_names::index(budget, modules, ids.as_slice())?;
        for ((((_, module), id), table), storage) in modules
            .iter()
            .zip(ids.as_slice())
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            world.resolve_imports_in(
                budget,
                *id,
                module,
                &by_name,
                &mut table.diagnostics,
                storage,
            )?;
        }
        transaction::retire::finish(budget, by_name, Ok(()))?;

        let mut signature_checks = transaction::retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut signature_checks, &mut 0, modules.len())?;
        for ((((_, module), id), table), storage) in modules
            .iter()
            .zip(ids.as_slice())
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            signature_checks.push(world.lower_signatures(
                budget,
                *id,
                module,
                &mut table.diagnostics,
                storage,
            )?);
        }
        world.refresh_resource_shapes_in(budget)?;
        budget.work(1)?;
        budget.poll()?;
        for (((checks, module_id), table), storage) in signature_checks
            .into_iter()
            .zip(ids.as_slice())
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            world.validate_signature_types_in(
                budget,
                *module_id,
                checks,
                &mut table.diagnostics,
                storage,
            )?;
        }
        for ((id, table), storage) in ids
            .as_slice()
            .iter()
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            world.validate_opaque_copy_contracts_in(
                budget,
                *id,
                &mut table.diagnostics,
                storage,
            )?;
        }
        // Whether two functions under one name can be told apart is a question
        // about their first parameters, so it is asked once those exist.
        for ((id, table), storage) in ids
            .as_slice()
            .iter()
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            world.check_overloads_in(budget, *id, &mut table.diagnostics, storage)?;
            world.check_public_signatures_in(budget, *id, &mut table.diagnostics, storage)?;
            world.check_conformances_in(budget, *id, &mut table.diagnostics, storage)?;
        }
        world.register_derived_codecs_in(budget, modules, ids.as_slice())?;

        world.publish_prelude_in(budget, ids.as_slice()[prelude_index])?;

        for ((id, table), storage) in ids
            .as_slice()
            .iter()
            .zip(tables.as_mut_slice())
            .zip(table_storage.as_slice())
        {
            world.resolve_resource_cleanups_in(budget, *id, &mut table.diagnostics, storage)?;
        }
        inhabited::check_tables_in(
            budget,
            &world,
            tables.as_mut_slice(),
            table_storage.as_slice(),
        )?;

        let world = output::freeze_world(budget, world)?;

        (world, tables, table_storage, ids)
    };

    let module_of = |id: ModuleId| -> &ast::Module {
        modules[id.0 as usize - crate::check::world::STD_MODULES].1
    };
    let table_index = |id: ModuleId| id.0 as usize - crate::check::world::STD_MODULES;

    // Consts first, in dependency order: their types feed everything else.
    let const_graph = const_graph::check(
        budget,
        &world,
        modules,
        tables.as_mut_slice(),
        table_storage.as_slice(),
    )?;
    let counters = inference.as_ref().map(|request| request.counters);
    let mut const_tys = output::const_types(budget, world.consts.len())?;
    let mut catalog = inference
        .as_ref()
        .map(|request| {
            let reused = if reuses_declarations {
                request
                    .previous
                    .and_then(|previous| previous.assembly.as_ref())
                    .map(|inputs| inputs.initial_catalog(budget, &world, const_tys.as_ref()))
                    .transpose()?
                    .flatten()
            } else {
                None
            };
            match reused {
                Some(catalog) => Ok(catalog),
                None => definitions::outline::Catalog::create_bound(
                    budget,
                    &world,
                    request.sources,
                    const_tys.as_ref(),
                ),
            }
        })
        .transpose()?;
    let reusable = if reuses_declarations {
        inference
            .as_ref()
            .and_then(|v| v.previous)
            .and_then(|v| v.assembly.as_ref())
            .map(|inputs| inputs.reuse(budget, &world))
            .transpose()?
            .flatten()
    } else {
        None
    };
    let (coordinates, bindings) = if let Some((coordinates, bindings)) = reusable {
        (Some(coordinates), Some(bindings))
    } else {
        let coordinates = match (&catalog, &inference) {
            (Some(catalog), Some(request)) => Some(definitions::components::Coordinates::create(
                budget,
                &world,
                &catalog.keys,
                request.sources,
            )?),
            _ => None,
        };
        let bindings = coordinates
            .as_ref()
            .map(|coordinates| {
                let bindings = definitions::components::Projection::identity_bindings(
                    budget,
                    &world,
                    coordinates,
                )?;
                assembly::AssemblyInputs::freeze_bindings(budget, bindings)
            })
            .transpose()?;
        (coordinates, bindings)
    };
    let mut pass = match (&catalog, &coordinates, &bindings, &inference) {
        (Some(_), Some(coordinates), Some(bindings), Some(request)) => Some(
            definitions::InferencePass::new(budget, &world, coordinates, bindings, request)?,
        ),
        _ => None,
    };
    for id in &const_graph.order {
        let i = id.0 as usize;
        let info = &world.consts[i];
        let (module_id, value) = (info.module, info.value);
        let ast = module_of(module_id);
        let table = table_index(module_id);
        let check = |recorder: Option<&definitions::LookupRecorder>| {
            definitions::BodyResult::check(budget, |previous, storage| {
                if recorder.is_some()
                    && let Some(counters) = counters
                {
                    counters
                        .executions
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                infer::check_const_body_recording_in(
                    budget,
                    &world,
                    module_id,
                    ast,
                    ConstId(i as u32),
                    value,
                    const_tys.as_ref(),
                    previous,
                    storage,
                    recorder,
                )
            })
        };
        let ty = match &mut pass {
            Some(pass) => {
                let catalog = catalog.as_ref().expect("inference catalog");
                let ty = pass.typed_body(
                    budget,
                    catalog,
                    &catalog.keys.constants[i],
                    module_id.0 as usize,
                    info.span,
                    &mut tables.as_mut_slice()[table],
                    &table_storage.as_slice()[table],
                    |recorder| check(Some(recorder)).map(|(ty, body)| (Some(ty), body)),
                )?;
                ty.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
            }
            None => {
                let (ty, body) = check(None)?;
                body.assemble(
                    budget,
                    &mut tables.as_mut_slice()[table],
                    &table_storage.as_slice()[table],
                )?;
                ty
            }
        };
        output::replace_const_type(budget, &mut const_tys.as_mut()[i], ty)?;
        if let Some(catalog) = &mut catalog {
            catalog.update_constant(budget, &world, i, &const_tys.as_ref()[i])?;
        }
        // A module-level binding lives forever and may be read repeatedly.
        if world.is_linear_in(budget, module_id, &const_tys.as_ref()[i], &[])? {
            budget.work(1)?;
            let info = &world.consts[i];
            let table = table_index(info.module);
            entry::linear_constant(
                budget,
                info.span,
                &info.name,
                &mut tables.as_mut_slice()[table],
                &table_storage.as_slice()[table],
            )?;
        }
    }
    for i in 0..world.fns.len() {
        let module_id = world.fns[i].module;
        let ast = module_of(module_id);
        let table = table_index(module_id);
        let check = |recorder: Option<&definitions::LookupRecorder>| {
            definitions::BodyResult::check(budget, |previous, storage| {
                if recorder.is_some()
                    && let Some(counters) = counters
                {
                    counters
                        .executions
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                infer::check_fn_body_recording_in(
                    budget,
                    &world,
                    module_id,
                    ast,
                    FnId(i as u32),
                    const_tys.as_ref(),
                    previous,
                    storage,
                    recorder,
                )
                .map(|checked| ((), checked))
            })
            .map(|(_, body)| body)
        };
        match &mut pass {
            Some(pass) => {
                let catalog = catalog.as_ref().expect("inference catalog");
                pass.body(
                    budget,
                    catalog,
                    &catalog.keys.functions[i],
                    module_id.0 as usize,
                    world.fns[i].span,
                    &mut tables.as_mut_slice()[table],
                    &table_storage.as_slice()[table],
                    |recorder| check(Some(recorder)),
                )?
            }
            None => check(None)?.assemble(
                budget,
                &mut tables.as_mut_slice()[table],
                &table_storage.as_slice()[table],
            )?,
        }
    }
    for i in 0..world.tests.len() {
        let module_id = world.tests[i].module;
        let ast = module_of(module_id);
        let table = table_index(module_id);
        let check = |recorder: Option<&definitions::LookupRecorder>| {
            definitions::BodyResult::check(budget, |previous, storage| {
                if recorder.is_some()
                    && let Some(counters) = counters
                {
                    counters
                        .executions
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                infer::check_test_body_recording_in(
                    budget,
                    &world,
                    module_id,
                    ast,
                    i,
                    const_tys.as_ref(),
                    previous,
                    storage,
                    recorder,
                )
                .map(|checked| ((), checked))
            })
            .map(|(_, body)| body)
        };
        match &mut pass {
            Some(pass) => {
                let catalog = catalog.as_ref().expect("inference catalog");
                pass.body(
                    budget,
                    catalog,
                    &catalog.keys.tests[i],
                    module_id.0 as usize,
                    world.tests[i].span,
                    &mut tables.as_mut_slice()[table],
                    &table_storage.as_slice()[table],
                    |recorder| check(Some(recorder)),
                )?
            }
            None => check(None)?.assemble(
                budget,
                &mut tables.as_mut_slice()[table],
                &table_storage.as_slice()[table],
            )?,
        }
    }

    let mut archive = pass.map(definitions::InferencePass::finish);
    if let (Some(archive), Some(coordinates), Some(bindings), Some(catalog)) = (
        archive.as_mut(),
        coordinates.as_ref(),
        bindings.as_ref(),
        catalog.as_ref(),
    ) {
        let next =
            assembly::AssemblyInputs::create(budget, &world, coordinates, bindings, catalog)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let old = std::mem::replace(
            &mut archive.assembly,
            owner.create(|| Some(next)).into_inner(),
        );
        transaction::retire::finish(budget, old, Ok(()))?;
    }

    let id_count = ids.as_slice().len();
    let entry_index = if entry < id_count { entry } else { 0 };
    let entry_producer = output::prepare_module_id(budget)?;
    let entry_id = output::module_id(entry_producer, ids.as_slice()[entry_index])?;
    let main = if entry >= id_count {
        entry::invalid(
            budget,
            entry,
            id_count,
            &mut tables.as_mut_slice()[entry_index],
            &table_storage.as_slice()[entry_index],
        )?;
        output::no_main(budget)?
    } else {
        entry::validate(
            budget,
            &world,
            *entry_id.as_ref(),
            &mut tables.as_mut_slice()[entry_index],
            &table_storage.as_slice()[entry_index],
        )?
    };
    ids.finish().retire_in(budget)?;

    // Effects read the resolution tables, so they are only meaningful once
    // names and types check out; running them over a broken program would
    // report effects nobody wrote. The gate is on *errors*: a warning must
    // never silently switch effect checking off.
    if sound(budget, tables.as_slice())? {
        match (
            archive.as_mut(),
            inference.as_ref(),
            catalog.as_ref(),
            coordinates.as_ref(),
            bindings.as_ref(),
        ) {
            (Some(current), Some(request), Some(catalog), Some(coordinates), Some(bindings)) => {
                let mut pass = definitions::globals::LinearityPass {
                    world: &world,
                    catalog,
                    coordinates,
                    bindings,
                    current,
                    previous: request.previous,
                    counters: request.counters,
                };
                linear::check_reusing(
                    budget,
                    &world,
                    modules,
                    tables.as_mut_slice(),
                    table_storage.as_slice(),
                    Some(&mut pass),
                )?;
            }
            _ => linear::check(
                budget,
                &world,
                modules,
                tables.as_mut_slice(),
                table_storage.as_slice(),
            )?,
        }
    }
    // Effects are inferred whatever else went wrong. Skipping the analysis on
    // a program that does not check made `wzi effects` and `wzi capabilities`
    // report `pure` and `nothing` for a program that reads files and prints:
    // an understatement, which is the dangerous direction for a manifest, and
    // the wall a marked calculus rules out
    // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    //
    // What an unresolved call costs is honest and bounded: its effects are
    // unknown, so anything past it is missing. `authority::unsoundness` says
    // so on any program whose errors are not merely about a clause.
    let report = sound(budget, tables.as_slice())?;
    let effects = match (
        report,
        archive.as_mut(),
        inference.as_ref(),
        catalog.as_ref(),
        coordinates.as_ref(),
        bindings.as_ref(),
    ) {
        (_, Some(current), Some(request), Some(catalog), Some(coordinates), Some(bindings)) => {
            let mut pass = definitions::globals::EffectPass {
                counters: request.counters,
                world: &world,
                catalog,
                coordinates,
                bindings,
                current,
                previous: request.previous,
            };
            effect_check::check_reusing(
                budget,
                &world,
                modules,
                tables.as_mut_slice(),
                table_storage.as_slice(),
                report,
                Some(&mut pass),
            )?
        }
        _ => effect_check::check(
            budget,
            &world,
            modules,
            tables.as_mut_slice(),
            table_storage.as_slice(),
            report,
        )?,
    };
    if report {
        match (
            archive.as_mut(),
            inference.as_ref(),
            catalog.as_ref(),
            coordinates.as_ref(),
            bindings.as_ref(),
        ) {
            (Some(current), Some(request), Some(catalog), Some(coordinates), Some(bindings)) => {
                let mut pass = definitions::globals::ReachPass {
                    world: &world,
                    catalog,
                    coordinates,
                    bindings,
                    current,
                    previous: request.previous,
                    counters: request.counters,
                };
                determinism::check_reusing(
                    budget,
                    &world,
                    modules,
                    tables.as_mut_slice(),
                    table_storage.as_slice(),
                    &effects,
                    Some(&mut pass),
                )?;
            }
            _ => determinism::check(
                budget,
                &world,
                modules,
                tables.as_mut_slice(),
                table_storage.as_slice(),
                &effects,
            )?,
        }
    }

    if let Some(bindings) = bindings {
        transaction::retire::finish(budget, bindings, Ok(()))?;
    }
    if let Some(coordinates) = coordinates {
        transaction::retire::finish(budget, coordinates, Ok(()))?;
    }
    if let Some(catalog) = catalog {
        transaction::retire::finish(budget, catalog, Ok(()))?;
    }
    if let Some(request) = inference.as_mut() {
        request.output = archive;
    }
    checked_producer.create(output::CheckedParts {
        world,
        module_tables: tables.finish(),
        table_storage: table_storage.finish(),
        const_tys,
        effects,
        entry: entry_id,
        main,
        const_graph,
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

    struct CancelAtWork {
        control: CompilerControl,
        work: u64,
    }

    impl Budget for CancelAtWork {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.control.charge(usage)?;
            if self.control.usage().work == self.work {
                self.control.cancel_handle().cancel();
            }
            Ok(())
        }

        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }

        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }

        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    #[test]
    fn owned_index_projection_prepays_its_type_before_materialization() {
        let element = Ty::List(Box::new(Ty::Tuple(vec![Ty::Int, Ty::Bool])));
        let base = Ty::List(Box::new(element.clone()));
        let measured = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        assert_eq!(
            index_projection_in(&measured, &base, Some(IndexKind::ListIndex)),
            Ok(Some((element.clone(), false)))
        );
        let usage = measured.usage();

        let exact = CompilerControl::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(
            index_projection_in(&exact, &base, Some(IndexKind::ListIndex)),
            Ok(Some((element.clone(), false)))
        );
        assert_eq!(exact.usage(), usage);

        let retirement_probe = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let retirement = element.retirement_work_in(&retirement_probe).unwrap();
        retirement_probe.work(retirement).unwrap();
        let retirement_usage = retirement_probe.usage();
        let prepayment = 1 + retirement_usage.work;
        let one_under = control(prepayment - 1);
        let error = index_projection_in(&one_under, &base, Some(IndexKind::ListIndex)).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage().storage, retirement_usage.storage);
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CancelAtWork {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            work: prepayment,
        };
        assert_eq!(
            index_projection_in(&cancelled, &base, Some(IndexKind::ListIndex)),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.control.usage().work, prepayment);
        assert_eq!(cancelled.control.usage().storage, retirement_usage.storage);
        assert_eq!(
            cancelled.control.try_publish(),
            Err(CompilerError::Cancelled)
        );
    }
}
