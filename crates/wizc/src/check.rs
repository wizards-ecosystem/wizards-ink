mod assembly;
mod const_graph;
mod copy_variants;
mod definitions;
mod determinism;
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
mod standalone;
pub mod traits;
mod transaction;
pub mod types;
pub mod world;

pub use copy_variants::Decline;
pub(crate) use copy_variants::Ownership;
pub use definitions::{
    DeterminismResultIdentity, EffectResultIdentity, InferenceKind, InferenceResult,
    InferenceResultIdentity, LinearityResultIdentity, ReachResultIdentity, RetainedSemanticOwners,
    ShapeKind, ShapeResult, ShapeResultIdentity,
};
pub(crate) use definitions::{
    InferenceArchive, InferenceCounters, InferenceRequest, WorldReuse, with_inference_sources,
};
pub(crate) use output::{
    FilenameDiagnostics, ModuleReferences, PreparedChecked, PreparedTemporaryChecked, ReadyChecked,
};

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use crate::ast;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::diagnostics::{Diagnostic, Severity};

use const_graph::ConstGraph;
use definitions::components::Coordinates;
use definitions::outline::Catalog;
use definitions::rebind::Bindings;
use definitions::{BodyResult, LookupRecorder};
use transaction::retire::Transferred;
use types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use world::World;

static BYTE: Ty = Ty::Fixed(crate::numeric::IntKind::U8);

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
    pub(crate) effects: effects::EffectAnalysis,
    pub(crate) entry: ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    replacement_plan: Option<replacement::Plan>,
    copy_plan: Option<copy_variants::Plan>,
    execution_identity: Arc<()>,
}

impl Checked {
    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn module_tables(&self) -> &[ModuleTables] {
        &self.module_tables
    }

    pub fn effects(&self) -> &effects::EffectAnalysis {
        &self.effects
    }

    pub fn entry(&self) -> ModuleId {
        self.entry
    }

    pub fn tables(&self, module: ModuleId) -> &ModuleTables {
        &self.module_tables[table_index(module)]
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
        self.module_tables.iter().any(|table| {
            table
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error)
        })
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

    /// The ownership plan a frame of `module` runs: the general one, or the named Copy plan.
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

    /// The function bodies and calls that run the general plan for every instantiation, with why.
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

    /// Forgets the Copy plans: the control for a cost they remove.
    #[cfg(test)]
    pub(crate) fn drop_copy_plan(&mut self) {
        self.copy_plan = None;
    }

    /// Whether this direct call enters its callee's Copy plan from the given kind of frame.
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

#[derive(Debug)]
pub(crate) struct ExecutionModule {
    pub name: String,
    pub path: String,
    pub source: String,
    pub ast: AstIdentity,
    pub assembly: Weak<crate::project::AnalysisIdentity>,
    pub prelude: bool,
    pub malformed: bool,
}

pub(crate) struct AstIdentity(pub usize);

impl fmt::Debug for AstIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<bound AST>")
    }
}

/// Everything the interpreter needs to run one module's bodies without re-resolving.
#[derive(PartialEq, Default, Debug)]
pub struct ModuleTables {
    pub diagnostics: Vec<Diagnostic>,
    pub name_res: HashMap<ast::ExprId, NameRes>,
    pub marked_names: HashMap<ast::ExprId, MarkedName>,
    pub(crate) storage_roots: HashMap<ast::ExprId, StorageRoot>,
    pub call_res: HashMap<ast::ExprId, CallRes>,
    pub call_type_args: HashMap<ast::ExprId, Vec<types::Ty>>,
    /// For a call to a function with interface bounds, how its types meet each bound, in order.
    pub dictionaries: HashMap<ast::ExprId, Vec<world::Evidence>>,
    pub field_res: HashMap<ast::ExprId, u32>,
    pub index_kind: HashMap<ast::ExprId, IndexKind>,
    pub pat_res: HashMap<ast::PatId, PatRes>,
    pub iter_slots: HashMap<ast::ExprId, u32>,
    pub bodies: HashMap<ast::ExprId, BodyInfo>,
    pub closures: HashMap<ast::ExprId, ClosureInfo>,
    /// For `?.` members that already produce an Option, so the chain is not wrapped again.
    pub opt_flatten: HashMap<ast::ExprId, bool>,
    /// Expressions of type `Float`: arithmetic opcodes are chosen by static type.
    pub float_exprs: HashSet<ast::ExprId>,
    /// Expressions typed `Never` only because settling a hole's type made them so.
    pub hole_owed: HashSet<ast::ExprId>,
    /// Expressions whose type lacks `Copy`.
    pub linear_exprs: HashMap<ast::ExprId, types::Ty>,
    /// Frame slots that own linear results while an enclosing expression evaluates.
    pub linear_temps: HashMap<ast::ExprId, u32>,
    /// Pattern positions whose type lacks `Copy`.
    pub linear_pats: HashMap<ast::PatId, types::Ty>,
    /// What each scope exit closes on its way out ([linear::Drops]).
    pub drops: linear::Drops,
    /// What a panic at each expression leaves live in its current frame.
    pub unwind_drops: linear::Drops,
    /// Caller ownership after argument evaluation, before transfer, and on entry to a `scope`.
    pub pre_call_drops: HashMap<ast::ExprId, Vec<linear::Drop>>,
    /// Caller cleanup at each failed writeback in resolved parameter order.
    pub writeback_drops: HashMap<(ast::ExprId, u32), Vec<linear::Drop>>,
    /// Every binding the module introduces, with the range it is visible over.
    pub bindings: Vec<Binding>,
    /// Every `???` in the module, and the type that belongs there.
    pub holes: Vec<Hole>,
    /// For each function value flowing into a typed position, the row its authority must fit.
    pub fn_flows: HashMap<ast::ExprId, types::Row>,
    /// The resolved type of every expression.
    pub expr_tys: HashMap<ast::ExprId, types::Ty>,
    pub pat_tys: HashMap<ast::PatId, types::Ty>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct StorageRoot {
    pub body: ast::ExprId,
    pub slot: u32,
}

/// A `???`: a place the program does not fill in yet ([docs/design/compiler-architecture.md]).
#[derive(Clone, PartialEq, Debug)]
pub struct Hole {
    pub expr: ast::ExprId,
    pub span: crate::span::Span,
    pub ty: types::Ty,
    /// The type text its warning and its run-time panic both say, when anything pinned it down.
    pub expected: Option<String>,
}

/// One name a body introduces, with the source range it can be named over.
#[derive(Clone, PartialEq, Debug)]
pub struct Binding {
    pub name: String,
    pub ty: types::Ty,
    /// Where the name itself is written.
    pub decl: crate::span::Span,
    /// Where it becomes nameable: after its own `let`, not inside its initializer.
    pub visible_from: u32,
    /// The scope it belongs to: a block, a match arm, a loop body, a whole function.
    pub over: crate::span::Span,
    /// Whether it can be assigned: a `var`, or an `inout` parameter.
    pub assignable: bool,
    pub parameter: bool,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MarkedName {
    pub declaration: crate::span::Span,
    pub boundary: crate::span::Span,
}

#[derive(Clone, PartialEq, Debug)]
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
    /// `Type(..base, field: value)`: fields sourced `Given(0)` come from the base it writes into.
    StructUpdate(StructId),
    Variant(EnumId, u32),
    /// The callee expression evaluates to a function value.
    Value,
    /// A requirement called through an interface bound of the enclosing function.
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PatRes {
    Binding(u32),
    /// `fields` pairs each payload index with the pattern that matches it.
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
#[derive(Clone, PartialEq, Default, Debug)]
pub struct BodyInfo {
    pub slots: u32,
    pub slot_tys: Vec<types::Ty>,
    /// Lexical bounds, inherited by closures in this body.
    pub param_bounds: Vec<traits::TraitSet>,
    /// Slots shared with non-escaping closures live in reference cells.
    pub cells: HashSet<u32>,
    /// A spawned body's linear captures and the slots they move into when its task starts.
    pub entry_captures: Vec<(u32, u32)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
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

/// Where the standard sources sit among a program's modules.
#[derive(Clone, Copy)]
pub(crate) struct StandardModules {
    pub(crate) prelude: usize,
    pub(crate) json: Option<usize>,
}

struct Declarations {
    world: Arc<World>,
    slots: ModuleSlots,
}

struct ModuleSlots {
    ids: transaction::TransferredVec<ModuleId>,
    table_storage: transaction::TransferredVec<infer::TableStorage>,
    tables: transaction::TransferredVec<ModuleTables>,
}

impl ModuleSlots {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        let tables = transaction::TransferredVec::new(budget)?;
        let table_storage = transaction::TransferredVec::new(budget)?;
        let ids = transaction::TransferredVec::new(budget)?;
        Ok(Self {
            ids,
            table_storage,
            tables,
        })
    }

    fn each(
        &mut self,
    ) -> impl Iterator<Item = (ModuleId, &mut ModuleTables, &infer::TableStorage)> {
        self.ids
            .as_slice()
            .iter()
            .zip(self.tables.as_mut_slice())
            .zip(self.table_storage.as_slice())
            .map(|((id, table), storage)| (*id, table, storage))
    }
}

struct Recording<'request> {
    request: &'request InferenceRequest<'request>,
    bindings: Arc<Bindings>,
    coordinates: Coordinates,
    catalog: Catalog,
}

impl<'request> Recording<'request> {
    fn prepare(
        budget: &dyn Budget,
        world: &Arc<World>,
        request: &'request InferenceRequest<'request>,
        const_tys: &[Ty],
        reuses_declarations: bool,
    ) -> Result<Self, CompilerError> {
        let assembly = request
            .previous
            .filter(|_| reuses_declarations)
            .and_then(|previous| previous.assembly.as_ref());
        let reused_catalog = assembly
            .map(|inputs| inputs.initial_catalog(budget, world, const_tys))
            .transpose()?
            .flatten();
        let catalog = match reused_catalog {
            Some(catalog) => catalog,
            None => Catalog::new_bound(budget, world, request.sources, const_tys)?,
        };
        let reused_coordinates = assembly
            .map(|inputs| inputs.reuse(budget, world))
            .transpose()?
            .flatten();
        let (coordinates, bindings) = match reused_coordinates {
            Some(reused) => reused,
            None => {
                let coordinates =
                    Coordinates::create(budget, world, &catalog.keys, request.sources)?;
                let bindings = definitions::components::Projection::identity_bindings(
                    budget,
                    world,
                    &coordinates,
                )?;
                let bindings = assembly::AssemblyInputs::freeze_bindings(budget, bindings)?;
                (coordinates, bindings)
            }
        };
        Ok(Self {
            request,
            bindings,
            coordinates,
            catalog,
        })
    }

    fn bodies<'pass>(
        &'pass mut self,
        budget: &dyn Budget,
        world: &'pass World,
    ) -> Result<BodyRecording<'pass>, CompilerError> {
        Ok(BodyRecording {
            pass: definitions::InferencePass::new(
                budget,
                world,
                &self.coordinates,
                &self.bindings,
                self.request,
            )?,
            catalog: &mut self.catalog,
        })
    }

    fn replace_assembly(
        &self,
        budget: &dyn Budget,
        world: &Arc<World>,
        archive: &mut InferenceArchive,
    ) -> Result<(), CompilerError> {
        let next = assembly::AssemblyInputs::create(
            budget,
            world,
            &self.coordinates,
            &self.bindings,
            &self.catalog,
        )?;
        let owner = RetirementPermit::new(budget, 1)?;
        let old = std::mem::replace(
            &mut archive.assembly,
            owner.create(|| Some(next)).into_inner(),
        );
        transaction::retire::finish(budget, old, Ok(()))
    }

    fn retire(self, budget: &dyn Budget) -> Result<(), CompilerError> {
        transaction::retire::finish(budget, self.bindings, Ok(()))?;
        transaction::retire::finish(budget, self.coordinates, Ok(()))?;
        transaction::retire::finish(budget, self.catalog, Ok(()))
    }
}

struct BodyRecording<'pass> {
    pass: definitions::InferencePass<'pass>,
    catalog: &'pass mut Catalog,
}

struct Phase<'phase> {
    budget: &'phase dyn Budget,
    world: &'phase Arc<World>,
    modules: &'phase [(String, &'phase ast::Module)],
    tables: &'phase mut [ModuleTables],
    table_storage: &'phase [infer::TableStorage],
}

impl Phase<'_> {
    fn check_constants(
        &mut self,
        order: &[ConstId],
        const_tys: &mut Transferred<Vec<Ty>>,
        bodies: &mut Option<BodyRecording<'_>>,
    ) -> Result<(), CompilerError> {
        let (budget, world) = (self.budget, self.world);
        for id in order {
            let index = id.0 as usize;
            let info = &world.consts[index];
            let (module_id, value) = (info.module, info.value);
            let table = table_index(module_id);
            let ast = self.modules[table].1;
            let types = const_tys.as_ref();
            let check = |previous: ModuleTables,
                         storage: &mut infer::TableStorage,
                         recorder: Option<&LookupRecorder>| {
                infer::check_const_body_recording_in(
                    budget,
                    world,
                    module_id,
                    ast,
                    ConstId(index as u32),
                    value,
                    types,
                    previous,
                    storage,
                    recorder,
                )
            };
            let ty = match bodies {
                Some(BodyRecording { pass, catalog }) => {
                    let counters = pass.request.counters;
                    let ty = pass.typed_body(
                        budget,
                        catalog,
                        &catalog.keys.constants[index],
                        module_id.0 as usize,
                        info.span,
                        &mut self.tables[table],
                        &self.table_storage[table],
                        |recorder| {
                            check_recorded(budget, counters, |previous, storage| {
                                check(previous, storage, Some(recorder))
                            })
                            .map(|(ty, body)| (Some(ty), body))
                        },
                    )?;
                    ty.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?
                }
                None => {
                    let (ty, body) = BodyResult::check(budget, |previous, storage| {
                        check(previous, storage, None)
                    })?;
                    body.assemble(budget, &mut self.tables[table], &self.table_storage[table])?;
                    ty
                }
            };
            output::replace_const_type(budget, &mut const_tys.as_mut()[index], ty)?;
            if let Some(BodyRecording { catalog, .. }) = bodies {
                catalog.replace_constant(budget, world, index, &const_tys.as_ref()[index])?;
            }
            // A module-level binding lives forever and may be read repeatedly.
            if world.is_linear_in(budget, module_id, &const_tys.as_ref()[index], &[])? {
                budget.work(1)?;
                entry::linear_constant(
                    budget,
                    info.span,
                    &info.name,
                    &mut self.tables[table],
                    &self.table_storage[table],
                )?;
            }
        }
        Ok(())
    }

    fn check_definition(
        &mut self,
        definition: linear::Definition,
        const_tys: &[Ty],
        bodies: &mut Option<BodyRecording<'_>>,
    ) -> Result<(), CompilerError> {
        let (budget, world) = (self.budget, self.world);
        let (module_id, span) = match definition {
            linear::Definition::Function(id) => {
                let info = &world.fns[id.0 as usize];
                (info.module, info.span)
            }
            linear::Definition::Test(index) => {
                let info = &world.tests[index];
                (info.module, info.span)
            }
        };
        let table = table_index(module_id);
        let ast = self.modules[table].1;
        let check = |previous: ModuleTables,
                     storage: &mut infer::TableStorage,
                     recorder: Option<&LookupRecorder>| {
            match definition {
                linear::Definition::Function(id) => infer::check_fn_body_recording_in(
                    budget, world, module_id, ast, id, const_tys, previous, storage, recorder,
                ),
                linear::Definition::Test(index) => infer::check_test_body_recording_in(
                    budget, world, module_id, ast, index, const_tys, previous, storage, recorder,
                ),
            }
            .map(|checked| ((), checked))
        };
        match bodies {
            Some(BodyRecording { pass, catalog }) => {
                let counters = pass.request.counters;
                let key = match definition {
                    linear::Definition::Function(id) => &catalog.keys.functions[id.0 as usize],
                    linear::Definition::Test(index) => &catalog.keys.tests[index],
                };
                pass.body(
                    budget,
                    catalog,
                    key,
                    module_id.0 as usize,
                    span,
                    &mut self.tables[table],
                    &self.table_storage[table],
                    |recorder| {
                        check_recorded(budget, counters, |previous, storage| {
                            check(previous, storage, Some(recorder))
                        })
                        .map(|(_, body)| body)
                    },
                )
            }
            None => {
                let (_, body) =
                    BodyResult::check(budget, |previous, storage| check(previous, storage, None))?;
                body.assemble(budget, &mut self.tables[table], &self.table_storage[table])
            }
        }
    }

    fn resolve_entry(
        &mut self,
        entry: usize,
        ids: &[ModuleId],
    ) -> Result<(Transferred<ModuleId>, Transferred<Option<MainEntry>>), CompilerError> {
        let budget = self.budget;
        let entry_index = if entry < ids.len() { entry } else { 0 };
        let entry_producer = output::prepare_module_id(budget)?;
        let entry_id = output::module_id(entry_producer, ids[entry_index])?;
        let main = if entry >= ids.len() {
            entry::invalid(
                budget,
                entry,
                ids.len(),
                &mut self.tables[entry_index],
                &self.table_storage[entry_index],
            )?;
            output::no_main(budget)?
        } else {
            entry::validate(
                budget,
                self.world,
                *entry_id.as_ref(),
                &mut self.tables[entry_index],
                &self.table_storage[entry_index],
            )?
        };
        Ok((entry_id, main))
    }

    fn check_linearity(
        &mut self,
        reuse: Option<(&Recording<'_>, &mut InferenceArchive)>,
    ) -> Result<(), CompilerError> {
        let (budget, world, modules) = (self.budget, self.world, self.modules);
        match reuse {
            Some((recording, current)) => linear::check_reusing(
                budget,
                world,
                modules,
                self.tables,
                self.table_storage,
                Some(&mut definitions::globals::LinearityPass {
                    world,
                    catalog: &recording.catalog,
                    coordinates: &recording.coordinates,
                    bindings: &recording.bindings,
                    current,
                    previous: recording.request.previous,
                    counters: recording.request.counters,
                }),
            ),
            None => linear::check(budget, world, modules, self.tables, self.table_storage),
        }
    }

    fn infer_effects(
        &mut self,
        report: bool,
        reuse: Option<(&Recording<'_>, &mut InferenceArchive)>,
    ) -> Result<effects::EffectAnalysis, CompilerError> {
        let (budget, world, modules) = (self.budget, self.world, self.modules);
        match reuse {
            Some((recording, current)) => effects::check_reusing(
                budget,
                world,
                modules,
                self.tables,
                self.table_storage,
                report,
                Some(&mut definitions::globals::EffectPass {
                    counters: recording.request.counters,
                    world,
                    catalog: &recording.catalog,
                    coordinates: &recording.coordinates,
                    bindings: &recording.bindings,
                    current,
                    previous: recording.request.previous,
                }),
            ),
            None => effects::check(
                budget,
                world,
                modules,
                self.tables,
                self.table_storage,
                report,
            ),
        }
    }

    fn check_determinism(
        &mut self,
        effects: &effects::EffectAnalysis,
        reuse: Option<(&Recording<'_>, &mut InferenceArchive)>,
    ) -> Result<(), CompilerError> {
        let (budget, world, modules) = (self.budget, self.world, self.modules);
        match reuse {
            Some((recording, current)) => determinism::check_reusing(
                budget,
                world,
                modules,
                self.tables,
                self.table_storage,
                effects,
                Some(&mut definitions::globals::ReachPass {
                    world,
                    catalog: &recording.catalog,
                    coordinates: &recording.coordinates,
                    bindings: &recording.bindings,
                    current,
                    previous: recording.request.previous,
                    counters: recording.request.counters,
                }),
            ),
            None => determinism::check(
                budget,
                world,
                modules,
                self.tables,
                self.table_storage,
                effects,
            ),
        }
    }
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

pub(crate) fn never_yields(tables: &ModuleTables, ast: &ast::Module, expr: ast::ExprId) -> bool {
    matches!(ast.expr(expr).kind, ast::ExprKind::Hole)
        || matches!(tables.expr_tys.get(&expr), Some(Ty::Never))
}

/// What an index projection names as a place, and whether it went through a map entry.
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

/// A checked program. A caller that runs it carries the prelude too ([`crate::project::with_prelude`]).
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

pub(crate) fn check_loaded_program(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, None)
}

pub(crate) fn check_loaded_program_recording(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
    inference: &mut InferenceRequest<'_>,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, Some(inference))
}

fn table_index(id: ModuleId) -> usize {
    id.0 as usize - world::STD_MODULES
}

fn check_recorded<R>(
    budget: &dyn Budget,
    counters: &InferenceCounters,
    check: impl FnOnce(
        ModuleTables,
        &mut infer::TableStorage,
    ) -> Result<(R, ModuleTables), CompilerError>,
) -> Result<(R, BodyResult), CompilerError> {
    BodyResult::check(budget, |previous, storage| {
        counters.executions.fetch_add(1, Ordering::Relaxed);
        check(previous, storage)
    })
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

fn index_projection_target(base: &Ty, kind: Option<IndexKind>) -> Option<(&Ty, bool)> {
    match (base, kind?) {
        (Ty::List(element), IndexKind::ListIndex) => Some((element, false)),
        (Ty::List(_) | Ty::Bytes, IndexKind::ListSlice) => Some((base, false)),
        (Ty::Bytes, IndexKind::ListIndex) => Some((&BYTE, false)),
        (Ty::Map(_, value), IndexKind::MapKey) => Some((value, true)),
        _ => None,
    }
}

fn check_all(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules,
    mut inference: Option<&mut InferenceRequest<'_>>,
) -> Result<PreparedChecked, CompilerError> {
    budget.work(1)?;
    if standard.prelude >= modules.len() || standard.json.is_some_and(|json| json >= modules.len())
    {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let checked_producer = output::prepare_checked(budget)?;
    let reused = match inference
        .as_ref()
        .and_then(|request| request.previous_world.as_ref())
    {
        Some(previous) => previous.prepare(budget, entry, standard)?,
        None => None,
    };
    let reuses_declarations = reused.is_some();
    let Declarations { world, mut slots } = match reused {
        Some(world) => reused_declarations(budget, world, modules.len())?,
        None => declare_modules(budget, modules, standard)?,
    };
    let mut phase = Phase {
        budget,
        world: &world,
        modules,
        tables: slots.tables.as_mut_slice(),
        table_storage: slots.table_storage.as_slice(),
    };

    // Consts first, in dependency order: their types feed everything else.
    let const_graph =
        const_graph::check(budget, &world, modules, phase.tables, phase.table_storage)?;
    let mut const_tys = output::const_types(budget, world.consts.len())?;
    let mut recording = inference
        .as_deref()
        .map(|request| {
            Recording::prepare(
                budget,
                &world,
                request,
                const_tys.as_ref(),
                reuses_declarations,
            )
        })
        .transpose()?;
    let mut bodies = recording
        .as_mut()
        .map(|recording| recording.bodies(budget, &world))
        .transpose()?;
    phase.check_constants(&const_graph.order, &mut const_tys, &mut bodies)?;
    for index in 0..world.fns.len() {
        let function = linear::Definition::Function(FnId(index as u32));
        phase.check_definition(function, const_tys.as_ref(), &mut bodies)?;
    }
    for index in 0..world.tests.len() {
        let test = linear::Definition::Test(index);
        phase.check_definition(test, const_tys.as_ref(), &mut bodies)?;
    }
    let mut archive = bodies.map(|bodies| bodies.pass.finish());
    if let (Some(archive), Some(recording)) = (archive.as_mut(), recording.as_ref()) {
        recording.replace_assembly(budget, &world, archive)?;
    }

    let (entry_id, main) = phase.resolve_entry(entry, slots.ids.as_slice())?;
    slots.ids.finish().retire_in(budget)?;

    // The gate is on errors: a warning never switches a pass off.
    if sound(budget, phase.tables)? {
        phase.check_linearity(recording.as_ref().zip(archive.as_mut()))?;
    }
    // Effects run on a broken program too ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
    let report = sound(budget, phase.tables)?;
    let effects = phase.infer_effects(report, recording.as_ref().zip(archive.as_mut()))?;
    if report {
        phase.check_determinism(&effects, recording.as_ref().zip(archive.as_mut()))?;
    }

    if let Some(recording) = recording {
        recording.retire(budget)?;
    }
    if let Some(request) = inference.as_mut() {
        request.output = archive;
    }
    checked_producer.create(output::CheckedParts {
        world,
        module_tables: slots.tables.finish(),
        table_storage: slots.table_storage.finish(),
        const_tys,
        effects,
        entry: entry_id,
        main,
        const_graph,
    })
}

fn reused_declarations(
    budget: &dyn Budget,
    world: Arc<World>,
    module_count: usize,
) -> Result<Declarations, CompilerError> {
    let mut slots = ModuleSlots::new(budget)?;
    for index in 0..module_count {
        budget.work(1)?;
        slots.tables.push(budget, output::module_table(budget)?)?;
        slots
            .table_storage
            .push(budget, output::table_storage(budget)?)?;
        let id = u32::try_from(index + world::STD_MODULES).map_err(|_| budget.overflow_error())?;
        slots.ids.push(
            budget,
            output::module_id(output::prepare_module_id(budget)?, ModuleId(id))?,
        )?;
    }
    Ok(Declarations { world, slots })
}

fn declare_modules(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    standard: StandardModules,
) -> Result<Declarations, CompilerError> {
    let mut world = World::new_in(budget)?;
    // Registration reaches a conformance `std.json` writes through it, not by name.
    world.json_module = standard
        .json
        .map(|json| {
            u32::try_from(json + world::STD_MODULES)
                .map(ModuleId)
                .map_err(|_| budget.overflow_error())
        })
        .transpose()?;
    let mut slots = ModuleSlots::new(budget)?;
    register_modules(budget, &mut world, modules, &mut slots)?;
    // Signature lowering reads the prelude's interfaces before its functions are published.
    world.prelude_module = Some(slots.ids.as_slice()[standard.prelude]);
    resolve_imports(budget, &mut world, modules, &mut slots)?;
    check_signatures(budget, &mut world, modules, &mut slots)?;
    world.register_derived_codecs_in(budget, modules, slots.ids.as_slice())?;
    world.publish_prelude_in(budget, slots.ids.as_slice()[standard.prelude])?;
    for (id, table, storage) in slots.each() {
        world.resolve_resource_cleanups_in(budget, id, &mut table.diagnostics, storage)?;
    }
    inhabited::check_tables_in(
        budget,
        &world,
        slots.tables.as_mut_slice(),
        slots.table_storage.as_slice(),
    )?;
    let world = output::freeze_world(budget, world)?;
    Ok(Declarations { world, slots })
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

fn register_modules(
    budget: &dyn Budget,
    world: &mut World,
    modules: &[(String, &ast::Module)],
    slots: &mut ModuleSlots,
) -> Result<(), CompilerError> {
    for (name, module) in modules {
        budget.work(1)?;
        let staged_diagnostics = naming::check_module(budget, module)?;
        let mut table = output::module_table(budget)?;
        let storage = output::table_storage(budget)?;
        let id_producer = output::prepare_module_id(budget)?;
        let id = world.register_module_after_naming_in(
            budget,
            name,
            module,
            &mut table.as_mut().diagnostics,
            storage.as_ref(),
            staged_diagnostics,
        )?;
        let id = output::module_id(id_producer, id)?;
        slots.tables.push(budget, table)?;
        slots.table_storage.push(budget, storage)?;
        slots.ids.push(budget, id)?;
    }
    Ok(())
}

fn resolve_imports(
    budget: &dyn Budget,
    world: &mut World,
    modules: &[(String, &ast::Module)],
    slots: &mut ModuleSlots,
) -> Result<(), CompilerError> {
    let by_name = module_names::index(budget, modules, slots.ids.as_slice())?;
    for ((_, module), (id, table, storage)) in modules.iter().zip(slots.each()) {
        world.resolve_imports_in(
            budget,
            id,
            module,
            &by_name,
            &mut table.diagnostics,
            storage,
        )?;
    }
    transaction::retire::finish(budget, by_name, Ok(()))
}

fn check_signatures(
    budget: &dyn Budget,
    world: &mut World,
    modules: &[(String, &ast::Module)],
    slots: &mut ModuleSlots,
) -> Result<(), CompilerError> {
    let mut signature_checks = transaction::retire::admit(budget, 1, Vec::new)?;
    reserve_vec(budget, &mut signature_checks, &mut 0, modules.len())?;
    for ((_, module), (id, table, storage)) in modules.iter().zip(slots.each()) {
        signature_checks.push(world.lower_signatures(
            budget,
            id,
            module,
            &mut table.diagnostics,
            storage,
        )?);
    }
    world.refresh_resource_shapes_in(budget)?;
    budget.work(1)?;
    budget.poll()?;
    for (checks, (id, table, storage)) in signature_checks.into_iter().zip(slots.each()) {
        world.validate_signature_types_in(budget, id, checks, &mut table.diagnostics, storage)?;
    }
    for (id, table, storage) in slots.each() {
        world.validate_opaque_copy_contracts_in(budget, id, &mut table.diagnostics, storage)?;
    }
    // Telling two functions under one name apart reads their first parameters.
    for (id, table, storage) in slots.each() {
        world.check_overloads_in(budget, id, &mut table.diagnostics, storage)?;
        world.check_public_signatures_in(budget, id, &mut table.diagnostics, storage)?;
        world.check_conformances_in(budget, id, &mut table.diagnostics, storage)?;
    }
    Ok(())
}

#[cfg(test)]
mod interfaces;

#[cfg(test)]
mod tests;
