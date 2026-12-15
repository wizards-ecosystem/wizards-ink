mod arena;
mod assembly;
mod bit_iter;
mod components;
mod const_graph;
mod definitions;
pub mod effects;
mod entry;
pub mod escape;
pub mod exhaust;
pub(super) mod hole_fits;
pub mod infer;
pub mod inhabited;
pub mod linear;
mod module_names;
mod naming;
mod output;
mod plan_walk;
mod replacement;
mod standalone;
pub mod traits;
mod transaction;
pub mod types;
pub mod world;

pub use definitions::{
    EffectResultIdentity, InferenceKind, InferenceResult, InferenceResultIdentity,
    LinearityResultIdentity, RetainedSemanticOwners,
};
pub(super) use definitions::{
    InferenceArchive, InferenceCounters, InferenceRequest, WorldReuse, with_inference_sources,
};
pub(super) use output::{
    FilenameDiagnostics, ModuleReferences, PreparedChecked, PreparedTemporaryChecked, ReadyChecked,
};

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use wizir::ids::MainEntry;

use crate::ast;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{RetirementPermit, reserve_vec};
use crate::compiler_control::{CompilerError, CompilerProfile};
use crate::diagnostics::{Diagnostic, Severity};

use const_graph::ConstGraph;
use definitions::components::{BindingContext, BodySite, Coordinates};
use definitions::outline::Catalog;
use definitions::rebind::Bindings;
use definitions::{BodyResult, LookupRecorder};
use transaction::retire::Transferred;
use types::Ty;
use wizir::ids::{ConstId, EnumId, FnId, ModuleId, StructId};
use world::World;

static BYTE: Ty = Ty::Fixed(wizir::numeric::IntKind::U8);

/// A whole checked program: the entry module plus everything it imports.
#[derive(Debug)]
pub struct Checked {
    pub(super) world: Arc<World>,
    pub(super) module_tables: Vec<ModuleTables>,
    pub(super) const_tys: Vec<Ty>,
    pub(super) effects: effects::EffectAnalysis,
    pub(super) entry: ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    replacement_plan: Option<replacement::Plan>,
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

    /// The function of [`Self::main_entry`], when one checked.
    pub fn main_fn(&self) -> Option<FnId> {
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

    pub(super) fn execution_modules(&self) -> Option<&[ExecutionModule]> {
        self.execution_modules.as_deref()
    }

    pub(super) fn execution_identity(&self) -> &Arc<()> {
        &self.execution_identity
    }

    pub(super) fn replacement_read(
        &self,
        module: ModuleId,
        body: wizir::ids::ExprId,
        read: wizir::ids::ExprId,
        slot: u32,
    ) -> bool {
        self.replacement_plan
            .as_ref()
            .is_some_and(|plan| plan.contains(module, body, read, slot))
    }

    /// Every constant after those its initialiser reads.
    pub(crate) fn const_order(&self) -> &[ConstId] {
        &self.const_graph.order
    }

    pub(super) fn const_plan(
        &self,
        target: ConstId,
        mut resolved: impl FnMut(ConstId) -> bool,
    ) -> Vec<ConstId> {
        let mut seen = HashSet::from([target]);
        let mut stack = vec![(target, 0usize)];
        let mut order = Vec::new();
        while let Some((current, next)) = stack.last_mut() {
            if let Some(dependency) = self.const_graph.dependencies[current.0 as usize].get(*next) {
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
pub(super) struct ExecutionModule {
    pub name: String,
    pub path: String,
    pub source: String,
    pub ast: AstIdentity,
    pub assembly: Weak<crate::project::AnalysisIdentity>,
    pub prelude: bool,
    pub malformed: bool,
}

pub(super) struct AstIdentity(pub usize);

impl fmt::Debug for AstIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<bound AST>")
    }
}

/// Everything the interpreter needs to run one module's bodies without re-resolving.
#[derive(PartialEq, Default, Debug)]
pub struct ModuleTables {
    pub diagnostics: Vec<Diagnostic>,
    pub name_resolutions: HashMap<wizir::ids::ExprId, NameRes>,
    pub marked_names: HashMap<wizir::ids::ExprId, MarkedName>,
    storage_roots: HashMap<wizir::ids::ExprId, StorageRoot>,
    pub call_resolutions: HashMap<wizir::ids::ExprId, CallRes>,
    pub call_type_args: HashMap<wizir::ids::ExprId, Vec<types::Ty>>,
    /// For a call to a function with interface bounds, how its types meet each bound, in order.
    pub dictionaries: HashMap<wizir::ids::ExprId, Vec<world::Evidence>>,
    pub field_resolutions: HashMap<wizir::ids::ExprId, u32>,
    pub index_kind: HashMap<wizir::ids::ExprId, IndexKind>,
    pub pattern_resolutions: HashMap<wizir::ids::PatId, PatRes>,
    pub iter_slots: HashMap<wizir::ids::ExprId, u32>,
    pub bodies: HashMap<wizir::ids::ExprId, BodyInfo>,
    pub closures: HashMap<wizir::ids::ExprId, ClosureInfo>,
    /// For `?.` members that already produce an Option, so the chain is not wrapped again.
    pub opt_flatten: HashMap<wizir::ids::ExprId, bool>,
    /// Expressions of type `Float`: arithmetic opcodes are chosen by static type.
    pub float_exprs: HashSet<wizir::ids::ExprId>,
    /// Expressions typed `Never` only because settling a hole's type made them so.
    pub hole_owed: HashSet<wizir::ids::ExprId>,
    /// Expressions whose type lacks `Copy`.
    pub linear_exprs: HashMap<wizir::ids::ExprId, types::Ty>,
    /// Frame slots that own linear results while an enclosing expression evaluates.
    pub linear_temps: HashMap<wizir::ids::ExprId, u32>,
    /// Pattern positions whose type lacks `Copy`.
    pub linear_pats: HashMap<wizir::ids::PatId, types::Ty>,
    /// What each scope exit closes on its way out ([`linear::Drops`]).
    pub drops: linear::Drops,
    /// What a panic at each node leaves live in its current frame.
    pub unwind_drops: linear::Drops,
    /// Caller ownership after argument evaluation, before transfer, and on entry to a `scope`.
    pub pre_call_drops: HashMap<wizir::ids::ExprId, Vec<linear::Drop>>,
    /// Caller cleanup at each failed writeback in resolved parameter order.
    pub writeback_drops: HashMap<(wizir::ids::ExprId, u32), Vec<linear::Drop>>,
    /// Every binding the module introduces, with the range it is visible over.
    pub bindings: Vec<Binding>,
    /// Every `???` in the module, and the type that belongs there.
    pub holes: Vec<Hole>,
    /// For each function value flowing into a typed position, the row its authority must fit.
    pub fn_flows: HashMap<wizir::ids::ExprId, types::Row>,
    /// The resolved type of every expression.
    pub expr_tys: HashMap<wizir::ids::ExprId, types::Ty>,
    pub pat_tys: HashMap<wizir::ids::PatId, types::Ty>,
}

impl ModuleTables {
    pub(crate) fn linear_expr(&self, expr: wizir::ids::ExprId) -> bool {
        self.linear_exprs.contains_key(&expr)
    }

    pub(crate) fn linear_pat(&self, pat: wizir::ids::PatId) -> bool {
        self.linear_pats.contains_key(&pat)
    }

    pub(crate) fn linear_temp(&self, expr: wizir::ids::ExprId) -> Option<u32> {
        self.linear_temps.get(&expr).copied()
    }

    pub(crate) fn drops(
        &self,
        body: wizir::ids::ExprId,
        at: wizir::ids::Site,
    ) -> Option<&[linear::Drop]> {
        self.drops.get(&(body, at)).map(Vec::as_slice)
    }

    pub(crate) fn unwind_drops(
        &self,
        body: wizir::ids::ExprId,
        at: wizir::ids::Site,
    ) -> Option<&[linear::Drop]> {
        self.unwind_drops.get(&(body, at)).map(Vec::as_slice)
    }

    pub(crate) fn pre_call_drops(&self, call: wizir::ids::ExprId) -> Option<&[linear::Drop]> {
        self.pre_call_drops.get(&call).map(Vec::as_slice)
    }

    pub(crate) fn writeback_drops(
        &self,
        call: wizir::ids::ExprId,
        ordinal: u32,
    ) -> Option<&[linear::Drop]> {
        self.writeback_drops
            .get(&(call, ordinal))
            .map(Vec::as_slice)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct StorageRoot {
    pub body: wizir::ids::ExprId,
    pub slot: u32,
}

/// A `???`: a place the program does not fill in yet ([docs/design/compiler-architecture.md]).
#[derive(Clone, PartialEq, Debug)]
pub struct Hole {
    pub expr: wizir::ids::ExprId,
    pub span: wizir::span::Span,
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
    pub declaration: wizir::span::Span,
    /// Where it becomes nameable: after its own `let`, not inside its initializer.
    pub visible_from: u32,
    /// The scope it belongs to: a block, a match arm, a loop body, a whole function.
    pub over: wizir::span::Span,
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
    Builtin(wizir::ids::BuiltinId),
    Variant(EnumId, u32),
    StructCtor(StructId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MarkedName {
    pub declaration: wizir::span::Span,
    pub boundary: wizir::span::Span,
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
    Builtin(wizir::ids::BuiltinId),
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
    Default(wizir::ids::ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IndexKind {
    /// A position in a list or a `Bytes`.
    ListIndex,
    /// A range of a list or a `Bytes`.
    ListSlice,
    MapKey,
    /// A slot of an `Arena`, named by a `Handle` ([ADR-0206]).
    Slot,
    /// A node of a `Graph`, named by a `Handle`.
    Node,
    /// A link's payload in a `Graph`, named by a `Link`.
    Link,
}

impl IndexKind {
    pub fn is_domain(self) -> bool {
        matches!(self, Self::Slot | Self::Node | Self::Link)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PatRes {
    Binding(u32),
    /// `fields` pairs each payload index with the pattern that matches it.
    Variant {
        enumeration: EnumId,
        variant: u32,
        fields: Vec<(u32, wizir::ids::PatId)>,
    },
    Struct {
        id: StructId,
        fields: Vec<(u32, wizir::ids::PatId)>,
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
pub(super) struct StandardModules<'packages> {
    pub(super) prelude: usize,
    /// Where each of `standard::MODULES` sits, in that order, when the program loaded it.
    pub(super) modules: [Option<usize>; crate::standard::MODULE_COUNT],
    pub(super) packages: Option<&'packages Arc<crate::package::Packages>>,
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
        let (coordinates, bindings) = if let Some(reused) = reused_coordinates {
            reused
        } else {
            let coordinates = Coordinates::new_in(budget, world, &catalog.keys, request.sources)?;
            let bindings = definitions::components::Projection::identity_bindings(
                budget,
                world,
                &coordinates,
            )?;
            let bindings = assembly::AssemblyInputs::freeze_bindings(budget, bindings)?;
            (coordinates, bindings)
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
        let next = assembly::AssemblyInputs::new(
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

    fn analysis_pass<'pass>(
        &'pass self,
        world: &'pass World,
        current: &'pass mut InferenceArchive,
    ) -> definitions::globals::AnalysisPass<'pass> {
        definitions::globals::AnalysisPass {
            context: BindingContext {
                world,
                catalog: &self.catalog,
                coordinates: &self.coordinates,
                bindings: &self.bindings,
            },
            current,
            previous: self.request.previous,
            counters: self.request.counters,
        }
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
            let module_id = info.module;
            let table = table_index(module_id);
            let ty = self.constant_type(index, const_tys.as_ref(), bodies)?;
            output::replace_const_type(budget, &mut const_tys.as_mut()[index], ty)?;
            if let Some(BodyRecording { catalog, .. }) = bodies {
                let held = held_names(
                    budget,
                    self.modules[table].1,
                    &self.tables[table],
                    info.value,
                )?;
                catalog.replace_constant(
                    budget,
                    world,
                    index,
                    &const_tys.as_ref()[index],
                    &held,
                )?;
            }
            // A module-level binding lives forever and may be read repeatedly.
            if world.is_linear_in(budget, module_id, &const_tys.as_ref()[index], &[])? {
                budget.work(1)?;
                const_graph::linear_constant(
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

    fn constant_type(
        &mut self,
        index: usize,
        const_tys: &[Ty],
        bodies: &mut Option<BodyRecording<'_>>,
    ) -> Result<types::PrepaidTy, CompilerError> {
        let (budget, world) = (self.budget, self.world);
        let info = &world.consts[index];
        let (module_id, value) = (info.module, info.value);
        let table = table_index(module_id);
        let ast = self.modules[table].1;
        let check = |previous: ModuleTables,
                     storage: &mut infer::TableStorage,
                     recorder: Option<&LookupRecorder>| {
            infer::check_const_body(
                infer::BodyInput {
                    budget,
                    world,
                    module_id,
                    ast,
                    const_tys,
                    tables: previous,
                    table_storage: storage,
                    lookups: recorder,
                },
                ConstId(index as u32),
                value,
            )
        };
        if let Some(BodyRecording { pass, catalog }) = bodies {
            let counters = pass.request.counters;
            let site = BodySite {
                context: pass.context(catalog),
                module: module_id.0 as usize,
                key: &catalog.keys.constants[index],
                span: info.span,
            };
            let ty = pass.typed_body(
                budget,
                site,
                &mut self.tables[table],
                &self.table_storage[table],
                |recorder| {
                    check_recorded(budget, counters, |previous, storage| {
                        check(previous, storage, Some(recorder))
                    })
                    .map(|(ty, body)| (Some(ty), body))
                },
            )?;
            ty.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
        } else {
            let (ty, body) =
                BodyResult::check(budget, |previous, storage| check(previous, storage, None))?;
            body.assemble(budget, &mut self.tables[table], &self.table_storage[table])?;
            Ok(ty)
        }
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
            let input = infer::BodyInput {
                budget,
                world,
                module_id,
                ast,
                const_tys,
                tables: previous,
                table_storage: storage,
                lookups: recorder,
            };
            match definition {
                linear::Definition::Function(id) => infer::check_fn_body(input, id),
                linear::Definition::Test(index) => infer::check_test_body(input, index),
            }
            .map(|checked| ((), checked))
        };
        if let Some(BodyRecording { pass, catalog }) = bodies {
            let counters = pass.request.counters;
            let site = BodySite {
                context: pass.context(catalog),
                module: module_id.0 as usize,
                key: definitions::globals::definition_key(catalog, definition),
                span,
            };
            pass.body(
                budget,
                site,
                &mut self.tables[table],
                &self.table_storage[table],
                |recorder| {
                    check_recorded(budget, counters, |previous, storage| {
                        check(previous, storage, Some(recorder))
                    })
                    .map(|((), body)| body)
                },
            )
        } else {
            let ((), body) =
                BodyResult::check(budget, |previous, storage| check(previous, storage, None))?;
            body.assemble(budget, &mut self.tables[table], &self.table_storage[table])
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
            entry::invalid_entry_module(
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
        let mut pass =
            reuse.map(|(recording, current)| recording.analysis_pass(self.world, current));
        linear::check(
            self.budget,
            self.world,
            self.modules,
            self.tables,
            self.table_storage,
            pass.as_mut(),
        )
    }

    fn infer_effects(
        &mut self,
        report: bool,
        reuse: Option<(&Recording<'_>, &mut InferenceArchive)>,
    ) -> Result<effects::EffectAnalysis, CompilerError> {
        let mut pass =
            reuse.map(|(recording, current)| recording.analysis_pass(self.world, current));
        effects::check(
            self.budget,
            self.world,
            self.modules,
            self.tables,
            self.table_storage,
            report,
            pass.as_mut(),
        )
    }
}

/// The operands `expr` evaluates, up to and including the first that diverges at any depth.
pub(super) fn diverging_operands(
    tables: &ModuleTables,
    ast: &ast::Module,
    expr: wizir::ids::ExprId,
) -> Option<Vec<wizir::ids::ExprId>> {
    let mut operands = operands(tables, ast, expr)?;
    let last = operands
        .iter()
        .position(|&operand| diverges(tables, ast, operand))?;
    operands.truncate(last + 1);
    Some(operands)
}

pub(super) fn never_yields(
    tables: &ModuleTables,
    ast: &ast::Module,
    expr: wizir::ids::ExprId,
) -> bool {
    matches!(ast.expr(expr).kind, ast::ExprKind::Hole)
        || matches!(tables.expr_tys.get(&expr), Some(Ty::Never))
}

pub(super) fn index_projection_in(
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

pub(super) fn check_loaded_program(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules<'_>,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, None)
}

pub(super) fn check_loaded_program_recording(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules<'_>,
    inference: &mut InferenceRequest<'_>,
) -> Result<PreparedChecked, CompilerError> {
    check_all(budget, modules, entry, standard, Some(inference))
}

fn table_index(id: ModuleId) -> usize {
    id.0 as usize - wizir::language::std_modules()
}

/// The functions and constants a constant's initializer names, in the order it writes them.
fn held_names(
    budget: &dyn Budget,
    ast: &ast::Module,
    tables: &ModuleTables,
    value: wizir::ids::ExprId,
) -> Result<Vec<NameRes>, CompilerError> {
    let mut held = Vec::new();
    let mut pending = vec![value];
    while let Some(expr) = pending.pop() {
        budget.work(1)?;
        budget.lookup(4)?;
        if let Some(name @ (NameRes::Fn(_) | NameRes::Const(_))) =
            tables.name_resolutions.get(&expr).copied()
        {
            held.push(name);
        }
        pending.extend(ast.expression_children_in(budget, expr)?.into_iter().rev());
    }
    Ok(held)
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
    expr: wizir::ids::ExprId,
) -> Option<Vec<wizir::ids::ExprId>> {
    use ast::ExprKind;
    use wizir::expr::BinOp;
    Some(match &ast.expr(expr).kind {
        ExprKind::Field { base, .. } if !tables.name_resolutions.contains_key(&expr) => vec![*base],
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
        ExprKind::List(items) | ExprKind::Tuple(items) => items.clone(),
        _ => return None,
    })
}

/// Whether evaluating `expr` reaches, through operands at any depth, one that never yields.
fn diverges(tables: &ModuleTables, ast: &ast::Module, expr: wizir::ids::ExprId) -> bool {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if never_yields(tables, ast, expr) {
            return true;
        }
        pending.extend(operands(tables, ast, expr).into_iter().flatten());
    }
    false
}

fn index_projection_target(base: &Ty, kind: Option<IndexKind>) -> Option<(&Ty, bool)> {
    match (base, kind?) {
        (Ty::List(element), IndexKind::ListIndex) => Some((element, false)),
        (Ty::List(_) | Ty::Bytes, IndexKind::ListSlice) => Some((base, false)),
        (Ty::Bytes, IndexKind::ListIndex) => Some((&BYTE, false)),
        (Ty::Map(_, value), IndexKind::MapKey) => Some((value, true)),
        (Ty::Struct(_, args), IndexKind::Slot | IndexKind::Node) => Some((args.first()?, false)),
        (Ty::Struct(_, args), IndexKind::Link) => Some((args.get(1)?, false)),
        _ => None,
    }
}

fn check_all(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    entry: usize,
    standard: StandardModules<'_>,
    mut inference: Option<&mut InferenceRequest<'_>>,
) -> Result<PreparedChecked, CompilerError> {
    budget.work(1)?;
    if standard.prelude >= modules.len()
        || standard
            .modules
            .iter()
            .flatten()
            .any(|at| *at >= modules.len())
    {
        return Err(budget.stop_error(CompilerError::Invalidated));
    }
    let checked_producer = output::prepare_checked(budget)?;
    let reused = match inference
        .as_ref()
        .and_then(|request| request.previous_world.as_ref())
    {
        Some(previous) => previous.reusable_world(budget, entry, standard)?,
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
    let mut const_tys = output::const_tys(budget, world.consts.len())?;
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
    // Effects run on a broken program too ([ADR-0029]).
    let report = sound(budget, phase.tables)?;
    let effects = phase.infer_effects(report, recording.as_ref().zip(archive.as_mut()))?;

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
        let id = u32::try_from(index + wizir::language::std_modules())
            .map_err(|_| budget.overflow_error())?;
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
    standard: StandardModules<'_>,
) -> Result<Declarations, CompilerError> {
    let (mut world, mut slots, _) = outlined(budget, modules, standard)?;
    check_signatures(budget, &mut world, modules, &mut slots)?;
    world.register_derived_codecs_in(budget, modules, slots.ids.as_slice())?;
    world.publish_prelude_in(budget, slots.ids.as_slice()[standard.prelude])?;
    for (id, table, storage) in slots.each() {
        world.resolve_resource_cleanups_in(budget, id, &mut table.diagnostics, storage)?;
    }
    for ((_, module), (id, table, storage)) in modules.iter().zip(slots.each()) {
        world.check_binding_names_in(budget, id, module, &mut table.diagnostics, storage)?;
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

/// The world once every module's signatures are resolved, which the Wizzy checker's signature stage is
/// compared on, with each module's diagnostics so far.
pub(super) fn signatures(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    standard: StandardModules<'_>,
) -> Result<(Arc<World>, Vec<Vec<Diagnostic>>), CompilerError> {
    let Declarations { world, slots } = declare_modules(budget, modules, standard)?;
    let diagnostics = slots
        .tables
        .as_slice()
        .iter()
        .map(|table| table.diagnostics.clone())
        .collect();
    Ok((world, diagnostics))
}

/// The world once every module's names are registered and its imports resolved, which is the outline the
/// Wizzy compiler is compared on, with each module's diagnostics so far.
pub(super) fn outline(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    standard: StandardModules<'_>,
) -> Result<(Arc<World>, Vec<Vec<Diagnostic>>), CompilerError> {
    let (world, slots, _) = outlined(budget, modules, standard)?;
    let diagnostics = slots
        .tables
        .as_slice()
        .iter()
        .map(|table| table.diagnostics.clone())
        .collect();
    Ok((output::freeze_world(budget, world)?, diagnostics))
}

pub(super) fn imports_resolve(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    standard: StandardModules<'_>,
) -> Result<bool, CompilerError> {
    let (_, _, resolved) = outlined(budget, modules, standard)?;
    Ok(resolved)
}

fn outlined(
    budget: &dyn Budget,
    modules: &[(String, &ast::Module)],
    standard: StandardModules<'_>,
) -> Result<(World, ModuleSlots, bool), CompilerError> {
    let mut world = World::new_in(budget)?;
    for (held, at) in world.standard_modules.iter_mut().zip(standard.modules) {
        *held = at
            .map(|at| {
                u32::try_from(at + wizir::language::std_modules())
                    .map(ModuleId)
                    .map_err(|_| budget.overflow_error())
            })
            .transpose()?;
    }
    // Registration reaches a conformance `std.json` writes through it, not by name.
    world.json_module = world.standard_module(&crate::standard::JSON);
    world.packages = standard.packages.cloned();
    let mut slots = ModuleSlots::new(budget)?;
    register_modules(budget, &mut world, modules, &mut slots)?;
    // Signature lowering reads the prelude's interfaces before its functions are published.
    world.prelude_module = Some(slots.ids.as_slice()[standard.prelude]);
    world.seal_domains_in(budget, slots.ids.as_slice()[standard.prelude])?;
    let resolved = resolve_imports(budget, &mut world, modules, &mut slots)?;
    Ok((world, slots, resolved))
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
) -> Result<bool, CompilerError> {
    let by_name = module_names::index(budget, modules, slots.ids.as_slice())?;
    let mut resolved = true;
    for ((_, module), (id, table, storage)) in modules.iter().zip(slots.each()) {
        let before = table.diagnostics.len();
        world.resolve_imports_in(
            budget,
            id,
            module,
            &by_name,
            &mut table.diagnostics,
            storage,
        )?;
        resolved &= table.diagnostics.len() == before;
    }
    transaction::retire::finish(budget, by_name, Ok(resolved))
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
        signature_checks.push(world.lower_signatures_in(
            budget,
            id,
            module,
            &mut table.diagnostics,
            storage,
        )?);
    }
    world.refresh_shapes_and_trait_tables_in(budget)?;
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

fn check_program_with_prelude(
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
        modules: [None; crate::standard::MODULE_COUNT],
        packages: None,
    };
    let result = check_all(budget, all.as_slice(), entry, standard, None);
    all.finish_checked(budget, result)
}
