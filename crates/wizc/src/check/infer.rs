use std::collections::{HashMap, HashSet};

mod before_images;
mod bindings;
mod conversions;
mod finalize;
mod flows;
mod materialize;
mod members;
mod names;
mod operations;
mod primitives;
mod resources;
mod retirement;
mod suggestions;
use finalize::*;
use resources::{InferenceResources, ScopeBindings};
pub(crate) use resources::{PreparedDiagnosticCapacity, TableStorage};
use suggestions::*;
mod exclusivity;
mod obligations;
mod patterns;
mod probes;
mod recovery;
mod rejected;
mod transactions;
mod walk;
#[cfg(test)]
use transactions::InferenceTxn;

pub use exclusivity::Seg;
use exclusivity::{AccessPath, Exclusivity};
#[cfg(test)]
use obligations::Requirement;
use obligations::{Obligations, Phase};
#[cfg(test)]
use probes::ProbeViability;
use probes::{ProbeContext, ProbeOutcome, Probed, Probes};
use recovery::collect_recovery_marks;

use super::transaction::retire;
use super::transaction::{
    Append, Appended, Cloned, ControlledSnapshot, Journal, Journaled, Snapshot,
};

use crate::ast::{self, BinOp, ExprId, ExprKind, PatId, StrPart, UnOp};
use crate::check::exhaust;
use crate::check::types::*;

use crate::check::traits::{Trait, TraitSet};
use crate::check::world::{
    BoundScope, BoundWitness, Builtin, Entailment, Evidence, ParamSig, ReceiverUse, TypeDef,
    UfcsCandidates, UfcsSelection, ValueDef, World,
};
use crate::check::{
    ArgSource, Binding, BodyInfo, CallRes, CallTarget, CaptureSource, ClosureInfo, IndexKind,
    InoutMode, InoutSource, MarkedName, ModuleTables, NameRes, PatRes, StorageRoot,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
type CheckResult<T> = Result<T, CompilerError>;
type RecoveredBindings = (recovery::Bindings, HashMap<Span, (usize, usize)>);
use super::transaction::copy::BeforeImage;
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, copy_text, format_text, reserve_vec,
};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
#[path = "infer_tests.rs"]
mod tests;

pub fn check_fn_body(
    request: &CompilerRequest,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    fn_id: FnId,
    const_tys: &[Ty],
    tables: ModuleTables,
) -> CheckResult<ModuleTables> {
    check_fn_body_in(
        request.control(),
        world,
        module_id,
        ast,
        fn_id,
        const_tys,
        tables,
        &mut TableStorage::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_fn_body_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    fn_id: FnId,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
) -> CheckResult<ModuleTables> {
    check_fn_body_recording_in(
        budget,
        world,
        module_id,
        ast,
        fn_id,
        const_tys,
        tables,
        table_storage,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_fn_body_recording_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    fn_id: FnId,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
    lookups: Option<&super::definitions::LookupRecorder>,
) -> CheckResult<ModuleTables> {
    let info = world.fn_info(fn_id);
    let generics = fn_generic_names(budget, ast, info.body)?;
    let bounds = info.bounds.copy_in(budget)?;
    let mut checker = Checker::new(
        budget,
        world,
        module_id,
        ast,
        const_tys,
        tables,
        table_storage,
        generics,
        bounds,
    )?;
    checker.lookup_dependencies = lookups;
    checker.derived_body = world.is_derived(fn_id);
    checker.witnesses = &info.witnesses;
    checker.params = &info.params;
    let ret = checker.copy_ty(&info.ret)?;
    let ret = checker.share_type(ret)?;
    checker.push_body(info.body, ret, false)?;
    let mut roots = Vec::new();
    reserve_vec(budget, &mut roots, &mut 0, info.params.len())?;
    for param in &info.params {
        budget.work(1)?;
        budget.nodes(1)?;
        let ty = checker.copy_ty(&param.ty)?;
        let ty = checker.share_type(ty)?;
        roots.push(checker.reserve_param(param.inout, ty)?);
    }
    // A caller passes one dictionary per interface bound after the arguments,
    // so they land in the slots right after the parameters.
    for _ in &info.witnesses {
        budget.work(1)?;
        checker.reserve_hidden(materialize::dictionary_type(budget)?)?;
    }
    for (param, root) in info.params.iter().zip(roots) {
        budget.work(1)?;
        if param.inout
            && !matches!(ast.pat(param.pattern).kind, ast::PatKind::Path { ref segments, args: None } if segments.len() == 1)
        {
            checker.error("inout-pattern", param.span,
                "an `inout` parameter must be one plain name so its value has one place to write back to")?;
        }
        if param.read
            && !matches!(ast.pat(param.pattern).kind, ast::PatKind::Path { ref segments, args: None } if segments.len() == 1)
        {
            checker.error("read-pattern", param.span,
                "a `read` parameter must be one plain name: taking it apart would move the caller's value")?;
        }
        checker.bind_binder_pattern(param.pattern, &param.ty, false, true, Some(root))?;
    }
    for param in &info.params {
        budget.work(1)?;
        if let Some(default) = param.default {
            checker.push_body(default, checker.copy_ty(&param.ty)?, false)?;
            checker.const_mode = true;
            checker.infer_expr(default, Some(&param.ty))?;
            checker.const_mode = false;
            checker.pop_body()?;
        }
    }
    if checker.names_numeric_domain(&info.ret)? {
        // The result type is the context a returned literal takes its domain
        // from, and inference unifies against it.
        checker.infer_expr(info.body, Some(&info.ret))?;
    } else {
        let body_ty = checker.infer_expr(info.body, None)?;
        checker.check_body_result(info.body, &body_ty, &info.ret)?;
    }
    checker.pop_body()?;
    checker.finish()
}

pub fn check_test_body(
    request: &CompilerRequest,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    test_index: usize,
    const_tys: &[Ty],
    tables: ModuleTables,
) -> CheckResult<ModuleTables> {
    check_test_body_in(
        request.control(),
        world,
        module_id,
        ast,
        test_index,
        const_tys,
        tables,
        &mut TableStorage::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_test_body_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    test_index: usize,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
) -> CheckResult<ModuleTables> {
    check_test_body_recording_in(
        budget,
        world,
        module_id,
        ast,
        test_index,
        const_tys,
        tables,
        table_storage,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_test_body_recording_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    test_index: usize,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
    lookups: Option<&super::definitions::LookupRecorder>,
) -> CheckResult<ModuleTables> {
    let body = world.tests[test_index].body;
    let mut checker = Checker::new(
        budget,
        world,
        module_id,
        ast,
        const_tys,
        tables,
        table_storage,
        Vec::new(),
        Vec::new(),
    )?;
    checker.lookup_dependencies = lookups;
    let unit = checker.unit_type()?;
    let result = (|| {
        checker.push_body(body, checker.copy_ty(&unit)?, false)?;
        let body_ty = checker.infer_expr(body, None)?;
        let result = checker.check_body_result(body, &body_ty, &unit);
        retire::finish(budget, body_ty, result)?;
        checker.pop_body()
    })();
    retire::finish(budget, unit, result)?;
    checker.finish()
}

#[allow(clippy::too_many_arguments)]
pub fn check_const_body(
    request: &CompilerRequest,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    const_id: ConstId,
    value: ExprId,
    const_tys: &[Ty],
    tables: ModuleTables,
) -> CheckResult<(Ty, ModuleTables)> {
    let (ty, tables) = check_const_body_in(
        request.control(),
        world,
        module_id,
        ast,
        const_id,
        value,
        const_tys,
        tables,
        &mut TableStorage::default(),
    )?;
    Ok((ty.transfer(), tables))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_const_body_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    const_id: ConstId,
    value: ExprId,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
) -> CheckResult<(PrepaidTy, ModuleTables)> {
    check_const_body_recording_in(
        budget,
        world,
        module_id,
        ast,
        const_id,
        value,
        const_tys,
        tables,
        table_storage,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::check) fn check_const_body_recording_in(
    budget: &dyn Budget,
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    const_id: ConstId,
    value: ExprId,
    const_tys: &[Ty],
    tables: ModuleTables,
    table_storage: &mut TableStorage,
    lookups: Option<&super::definitions::LookupRecorder>,
) -> CheckResult<(PrepaidTy, ModuleTables)> {
    if let Some(lookups) = lookups {
        lookups.constant_signature(budget, const_id)?;
    }
    let annotation =
        materialize::copy_optional_ty(budget, world.const_info(const_id).annotation.as_ref())?;
    let mut checker = Checker::new(
        budget,
        world,
        module_id,
        ast,
        const_tys,
        tables,
        table_storage,
        Vec::new(),
        Vec::new(),
    )?;
    checker.lookup_dependencies = lookups;
    let unit = checker.unit_type()?;
    checker.push_body(value, unit, false)?;
    checker.const_mode = true;
    let ty = checker.infer_expr(value, annotation.as_ref())?;
    checker.const_mode = false;
    checker.settle_constant_rows()?;
    // A constant has the type it is declared with, whose rows may be wider than its value's.
    let resolved = checker.resolve_settled_prepaid(annotation.as_ref().unwrap_or(&ty))?;
    checker.pop_body()?;
    Ok((resolved, checker.finish()?))
}

/// The names a function's type parameters are written with: a conformance's
/// parameters lead those of the functions its block declares.
fn fn_generic_names(
    budget: &dyn Budget,
    ast: &ast::Module,
    body: ExprId,
) -> CheckResult<Vec<String>> {
    for item in &ast.items {
        budget.work(1)?;
        if let ast::Item::Fn(def) = item
            && def.body == body
        {
            let leading: &[ast::GenericParam] =
                match def.conformance.map(|item| &ast.items[item as usize]) {
                    Some(ast::Item::Conform(conform)) => &conform.generics,
                    _ => &[],
                };
            budget.nodes(1)?;
            let mut names = RetirementPermit::new(budget, 1)?.create(Vec::new);
            reserve_vec(
                budget,
                names.as_mut(),
                &mut 0,
                leading.len() + def.generics.len(),
            )?;
            for generic in leading.iter().chain(&def.generics) {
                budget.work(1)?;
                budget.nodes(1)?;
                let name = copy_text(budget, &generic.name.text)?;
                names.as_mut().push(name);
            }
            budget.poll()?;
            return Ok(names.into_inner());
        }
    }
    Ok(Vec::new())
}

#[derive(Clone, Debug, PartialEq)]
struct LocalInfo {
    assignable: bool,
    is_param: bool,
    ty: Ty,
    /// Which [Binding] this is, so an unused one can say where it was written.
    binding: Option<usize>,
    /// Whether the name was ever mentioned after it was bound.
    ///
    /// Any mention counts, including assigning to a `var`: telling a read from
    /// a write is a narrower question than this one asks, and answering it
    /// wrongly would report a name the author does use.
    used: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct CaptureInfo {
    source: CaptureSource,
    key: CaptureKey,
    ty: Ty,
    mutability: Mutability,
}

/// What a capture carries: a name the closure mentions, or one of the
/// enclosing function's dictionaries, which every closure in it carries first.
#[derive(Clone, Debug, PartialEq)]
enum CaptureKey {
    Name(String),
    Dictionary(u32),
}

impl CaptureKey {
    fn names(&self, budget: &dyn Budget, name: &str) -> CheckResult<bool> {
        match self {
            Self::Name(own) => crate::compiler_control::materialize::text_eq(budget, own, name),
            Self::Dictionary(_) => Ok(false),
        }
    }
}

/// Whether a captured name can be assigned through, and if not, why not.
///
/// The reason is kept rather than folded into a `bool`, because the two are
/// different mistakes and the advice for one is wrong for the other: telling
/// someone to write `var` on a variable they already wrote `var` on sends
/// them looking for a typo instead of at the closure.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mutability {
    Yes,
    /// Declared with `let`.
    Declared,
    /// Reached through a closure that outlives the frame, so what it holds is
    /// a copy ([spec/05](../../../../docs/spec/05-functions.md)).
    Copied,
}

#[derive(Clone, Debug)]
struct BodyCtx {
    storage: usize,
    key: ExprId,
    ret: Ty,
    escaping: bool,
    recovery: Option<Span>,
    locals: Vec<LocalInfo>,
    scopes: Vec<ScopeBindings>,
    captures: Vec<CaptureInfo>,
    cells: HashSet<u32>,
    capture_cells: HashSet<u32>,
    loop_depth: u32,
}

impl PartialEq for BodyCtx {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.ret == other.ret
            && self.escaping == other.escaping
            && self.recovery == other.recovery
            && self.locals == other.locals
            && self.scopes == other.scopes
            && self.captures == other.captures
            && self.cells == other.cells
            && self.capture_cells == other.capture_cells
            && self.loop_depth == other.loop_depth
    }
}

enum Resolved {
    Value(NameRes, Ty),
    MarkedLocal(MarkedName, Ty),
    BareVariants(Vec<(EnumId, u32)>),
    StructVariants(StructId, Vec<(EnumId, u32)>),
    EnumType(EnumId),
    StructType(StructId),
    Module(ModuleId),
    /// A name an import whose path did not resolve would have bound
    /// ([ADR-0119]).
    MarkedImport,
    AmbiguousBuiltin,
    Unknown,
}

#[derive(Clone, Copy)]
enum OpaqueNominal {
    Struct(StructId),
    Enum(EnumId),
}

#[derive(Clone, Copy)]
struct MethodSyntax {
    optional: bool,
    access_span: Option<Span>,
    open_paren_span: Option<Span>,
}

struct MethodReceiver {
    expr: ExprId,
    ty: Ty,
    optional: bool,
}

enum CallReceiver {
    Known(ExprId, Ty),
    Contextual(ExprId),
}

struct Unified;

impl Snapshot<Unifier> for Unified {
    type Prepared = UnifierCheckpoint;
    type Saved = UnifierCheckpoint;

    fn prepare(value: &Unifier) -> Self::Prepared {
        value.prepare_checkpoint()
    }
    fn open(value: &mut Unifier, prepared: Self::Prepared) -> Self::Saved {
        value.open_checkpoint(prepared)
    }

    fn restore(value: &mut Unifier, saved: Self::Saved) {
        value.rollback(saved);
    }

    fn commit(value: &mut Unifier, saved: Self::Saved) {
        value.commit(saved);
    }

    fn settled(value: &Unifier) -> bool {
        !value.has_open_transaction()
    }
}

impl ControlledSnapshot<Unifier> for Unified {
    fn prepare_in(value: &Unifier, budget: &dyn Budget) -> Result<Self::Prepared, CompilerError> {
        value.prepare_checkpoint_in(budget)
    }
    fn settlement_work(
        value: &Unifier,
        saved: &Self::Saved,
        rollback: bool,
        budget: &dyn Budget,
    ) -> CheckResult<u64> {
        value.settlement_work_in(saved, rollback, budget)
    }
}

macro_rules! settlement_field {
    (probes, $policy:ty, $value:expr, $saved:expr, $rollback:expr, $budget:expr, $enclosing:expr) => {
        probes::Probed::settlement_work_with_candidate(
            $value, $saved, $rollback, $budget, $enclosing,
        )
    };
    ($field:ident, $policy:ty, $value:expr, $saved:expr, $rollback:expr, $budget:expr, $enclosing:expr) => {
        <$policy as ControlledSnapshot<_>>::settlement_work($value, $saved, $rollback, $budget)
    };
}

macro_rules! inference_checker {
    (
        inputs { $( $input:ident: &'a $input_ty:ty, )* }
        state { $( $field:ident: $ty:ty => $policy:ty, )* }
    ) => {
        struct Checker<'a> {
            $( $input: &'a $input_ty, )*
            lookup_dependencies: Option<&'a super::definitions::LookupRecorder>,
            /// A derived codec's body: its dot calls resolve where their
            /// receivers' types are declared, so nothing the module itself
            /// declares can stand in for `std.json`'s functions.
            derived_body: bool,
            resources: InferenceResources,
            table_storage: &'a TableStorage,
            $( $field: $ty, )*
        }

        struct PreparedCheckpoint<'a> {
            $( $field: <$policy as Snapshot<$ty>>::Prepared, )*
            lifetime: std::marker::PhantomData<&'a ()>,
        }

        struct Checkpoint<'a> {
            $( $field: <$policy as Snapshot<$ty>>::Saved, )*
            lifetime: std::marker::PhantomData<&'a ()>,
        }

        impl<'a> Checker<'a> {
            fn prepare_checkpoint_in(&self, budget: &dyn Budget) -> Result<PreparedCheckpoint<'a>, CompilerError> {
                budget.work(1)?;
                budget.nodes(1)?;
                Ok(PreparedCheckpoint {
                    $( $field: <$policy as ControlledSnapshot<$ty>>::prepare_in(&self.$field, budget)?, )*
                    lifetime: std::marker::PhantomData,
                })
            }

            fn open_checkpoint(&mut self, prepared: PreparedCheckpoint<'a>) -> Checkpoint<'a> {
                Checkpoint {
                    $( $field: <$policy as Snapshot<$ty>>::open(&mut self.$field, prepared.$field), )*
                    lifetime: std::marker::PhantomData,
                }
            }

            fn settlement_work(&self, checkpoint: &Checkpoint<'a>, rollback: bool,
                enclosing: Option<&probes::SuspendedCandidate>) -> CheckResult<u64> {
                self.budget.work(1)?;
                let mut work = 1;
                $( work = super::transaction::retire::add(self.budget, work,
                    settlement_field!($field, $policy, &self.$field, &checkpoint.$field, rollback, self.budget, enclosing)?)?; )*
                if !rollback {
                    work = super::transaction::retire::add(self.budget, work,
                        self.probes.committed_work(self.tables.nested_after_commit(), self.budget)?)?;
                }
                Ok(work)
            }

            fn restore(&mut self, checkpoint: Checkpoint<'a>) {
                $( <$policy as Snapshot<$ty>>::restore(&mut self.$field, checkpoint.$field); )*
            }

            fn commit(&mut self, checkpoint: Checkpoint<'a>) {
                $( <$policy as Snapshot<$ty>>::commit(&mut self.$field, checkpoint.$field); )*
            }

            fn assert_settled(&self) {
                $( assert!(<$policy as Snapshot<$ty>>::settled(&self.$field),
                    concat!("unclosed inference transaction: ", stringify!($field))); )*
            }

            #[cfg(test)]
            fn assert_same(&self, other: &Self) {
                $( assert_eq!(self.$field, other.$field, stringify!($field)); )*
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq)]
struct PendingInout {
    call: ExprId,
    param: u32,
    ty: Ty,
    bounds: Vec<TraitSet>,
}

inference_checker! {
    inputs {
        budget: &'a dyn Budget,
        world: &'a World,
        ast: &'a ast::Module,
        const_tys: &'a [Ty],
        witnesses: &'a [BoundWitness],
        params: &'a [ParamSig],
    }
    state {
        module_id: ModuleId => Cloned,
        tables: Journal<ModuleTables> => Journaled,
        u: Unifier => Unified,
        bodies: Journal<Vec<BodyCtx>> => Journaled,
        generic_names: Vec<String> => Cloned,
        param_bounds: Vec<TraitSet> => Cloned,
        recovery_witnesses: Option<Vec<BoundWitness>> => Cloned,
        obligations: Obligations => Appended,
        span_hint: Span => Cloned,
        audit: Append<(Span, Ty)> => Appended,
        expr_tys: Append<(ExprId, Ty)> => Appended,
        pat_tys: Append<(PatId, Ty)> => Appended,
        scope_spans: Vec<Span> => Cloned,
        holes_found: Append<(ExprId, Ty)> => Appended,
        hole_roots: Append<(ExprId, Ty)> => Appended,
        reported_type_size: bool => Cloned,
        visible_from: Option<u32> => Cloned,
        bindings_start: usize => Cloned,
        call_type_args: Append<(ExprId, Vec<Ty>)> => Appended,
        inout_types: Append<PendingInout> => Appended,
        conversions: Append<conversions::PendingConversion> => Appended,
        flows: Append<flows::PendingFlow> => Appended,
        row_checks: Append<flows::PendingRowCheck> => Appended,
        const_mode: bool => Cloned,
        scope_depth: u32 => Cloned,
        probes: Probes => Probed,
    }
}

impl<'a> Checker<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        budget: &'a dyn Budget,
        world: &'a World,
        module_id: ModuleId,
        ast: &'a ast::Module,
        const_tys: &'a [Ty],
        tables: ModuleTables,
        table_storage: &'a TableStorage,
        generic_names: Vec<String>,
        param_bounds: Vec<TraitSet>,
    ) -> CheckResult<Self> {
        budget.work(1)?;
        budget.nodes(1)?;
        let bindings_start = tables.bindings.len();
        let tables = Journal::new(tables);
        let bodies = Journal::default();
        let u = Unifier::new_in(budget)?;
        let probes = Probes::default();
        let resources = InferenceResources::new(&u, &tables, &bodies, &probes);
        Ok(Checker {
            lookup_dependencies: None,
            derived_body: false,
            budget,
            world,
            module_id,
            ast,
            const_tys,
            witnesses: &[],
            params: &[],
            table_storage,
            resources,
            tables,
            u,
            bodies,
            generic_names,
            param_bounds,
            recovery_witnesses: None,
            obligations: Obligations::default(),
            span_hint: Span::new(0, 0),
            audit: Append::default(),
            expr_tys: Append::default(),
            pat_tys: Append::default(),
            scope_spans: Vec::new(),
            holes_found: Append::default(),
            hole_roots: Append::default(),
            reported_type_size: false,
            visible_from: None,
            bindings_start,
            call_type_args: Append::default(),
            inout_types: Append::default(),
            conversions: Append::default(),
            flows: Append::default(),
            row_checks: Append::default(),
            scope_depth: 0,
            const_mode: false,
            probes,
        })
    }

    fn infer_expr(&mut self, expr: ExprId, expected: Option<&Ty>) -> CheckResult<Ty> {
        let expected = self.copy_optional_ty(expected)?;
        walk::Walk::run(self, |walk| walk.infer(expr, expected))
    }

    #[cfg(test)]
    fn check_fn_call(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        args: &[ast::Arg],
        receiver: Option<CallReceiver>,
        span: Span,
    ) -> CheckResult<Ty> {
        let args = materialize::copy_args(self.budget, args)?;
        walk::Walk::run(self, |walk| {
            walk.function_call(expr, target, args, receiver, span, None)
        })
    }

    fn apply_used(&mut self, used: &[(usize, usize)]) -> CheckResult<()> {
        for &(body, local) in used {
            self.budget.work(1)?;
            self.mark_used(body, local)?;
        }
        Ok(())
    }

    fn begin_probe(&self) -> CheckResult<ProbeContext> {
        let locals = materialize::sequence(self.budget, &self.bodies, |body| {
            self.budget.work(1)?;
            self.budget.nodes(1)?;
            Ok(body.locals.len())
        })?;
        self.probes.begin(
            probes::Inputs {
                diagnostics: &self.tables.diagnostics,
                audit: &self.audit,
                holes_found: &self.holes_found,
                hole_roots: &self.hole_roots,
                obligations: &self.obligations,
                expr_tys: &self.expr_tys,
            },
            locals,
            self.budget,
        )
    }

    fn finish_probe(&mut self, context: ProbeContext) -> CheckResult<ProbeOutcome> {
        self.probes.finish(
            context,
            probes::Inputs {
                diagnostics: &self.tables.diagnostics,
                audit: &self.audit,
                holes_found: &self.holes_found,
                hole_roots: &self.hole_roots,
                obligations: &self.obligations,
                expr_tys: &self.expr_tys,
            },
            probes::Context {
                lookups: self.lookup_dependencies,
                budget: self.budget,
                unifier_storage: &self.resources.unifier,
                world: self.world,
                module: self.module_id,
                unifier: &mut self.u,
                bounds: &self.param_bounds,
                witnesses: self.recovery_witnesses.as_deref().unwrap_or(self.witnesses),
                names: &self.generic_names,
            },
        )
    }

    #[cfg(test)]
    fn probe_call(
        &mut self,
        check: impl FnOnce(&mut Self) -> CheckResult<()>,
    ) -> CheckResult<ProbeOutcome> {
        let context = self.begin_probe()?;
        let mut transaction = InferenceTxn::candidate(self)?;
        check(&mut transaction)?;
        let result = transaction.finish_probe(context)?;
        transaction.rollback()?;
        Ok(result)
    }

    fn recover_call_inputs(&mut self, expr: ExprId, args: &[ast::Arg]) -> CheckResult<bool> {
        if let Some(missing) = self.probes.recovered_input(expr, self.budget)? {
            return Ok(missing);
        }
        let (bindings, slots) = self.recovery_bindings()?;
        let report = recovery::Recovery::new(self.budget, self.world, self.module_id, self.ast)
            .call(expr, args, bindings)?;
        let missing = report.missing;
        let mut used_slots = Vec::new();
        let mut capacity = 0;
        for span in &report.uses {
            self.budget.work(1)?;
            self.budget.lookup(8)?;
            if let Some(slot) = slots.get(span) {
                self.budget.nodes(1)?;
                let required = used_slots
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut used_slots, &mut capacity, required)?;
                used_slots.push(*slot);
            }
        }
        self.budget.work(
            (used_slots.len() as u64)
                .checked_mul(2)
                .ok_or_else(|| self.budget.overflow_error())?,
        )?;
        self.budget.sort(used_slots.len() as u64, 16)?;
        used_slots.sort_unstable();
        self.budget.work(used_slots.len() as u64)?;
        used_slots.dedup();
        self.probes
            .recover(report, self.budget, &mut self.resources.probes)?;
        for (body, local) in used_slots {
            self.budget.work(1)?;
            if !self.bodies[body].locals[local].used {
                self.mark_used(body, local)?;
            }
        }
        Ok(missing)
    }

    fn recovery_bindings(&self) -> CheckResult<RecoveredBindings> {
        let mut recovered = recovery::Bindings::default();
        let mut slots = HashMap::new();
        let slot_storage = super::transaction::MapStorage::default();
        recovered.push_scope(self.budget)?;
        for (body, context) in self.bodies.iter().enumerate() {
            self.budget.work(1)?;
            for scope in &context.scopes {
                self.budget.work(1)?;
                for (name, entry) in scope {
                    self.budget.work(1)?;
                    let (declaration, local) = match entry {
                        resources::ScopeBinding::Local(slot) => {
                            let local = *slot as usize;
                            let binding = context.locals[local]
                                .binding
                                .expect("a scoped local has a binding");
                            (self.tables.bindings[binding].decl, Some(local))
                        }
                        resources::ScopeBinding::Marked(mark) => (mark.declaration, None),
                    };
                    let mut declarations = Vec::new();
                    reserve_vec(self.budget, &mut declarations, &mut 0, 1)?;
                    self.budget.nodes(1)?;
                    declarations.push(declaration);
                    recovered.bind(self.budget, copy_text(self.budget, name)?, declarations)?;
                    let Some(local) = local else { continue };
                    if self.recovery_boundary().is_some() && body + 1 != self.bodies.len() {
                        continue;
                    }
                    self.budget.lookup(8)?;
                    let new_entry = !slots.contains_key(&declaration);
                    slot_storage.reserve_insert(self.budget, &mut slots, new_entry)?;
                    if new_entry {
                        self.budget.nodes(1)?;
                    }
                    self.budget.lookup(8)?;
                    slots.insert(declaration, (body, local));
                }
            }
        }
        Ok((recovered, slots))
    }

    fn obligation_context(&self) -> obligations::Context<'_> {
        obligations::Context {
            lookups: self.lookup_dependencies,
            budget: self.budget,
            world: self.world,
            module: self.module_id,
            unifier: &self.u,
            bounds: &self.param_bounds,
            witnesses: self.active_witnesses(),
            names: &self.generic_names,
        }
    }

    fn record_ambiguous_holes(&mut self, args: &[ast::Arg]) -> CheckResult<()> {
        let mut holes = Vec::new();
        let mut capacity = 0;
        let mut missing = false;
        for arg in args {
            self.budget.work(1)?;
            collect_recovery_marks(
                self.budget,
                self.ast,
                arg.value,
                &mut holes,
                &mut capacity,
                &mut missing,
            )?;
        }
        self.budget.work(holes.len() as u64)?;
        self.budget.sort(holes.len() as u64, 4)?;
        holes.sort_unstable_by_key(|expr| expr.0);
        self.budget.work(holes.len() as u64)?;
        holes.dedup();
        for expr in holes {
            self.budget.work(1)?;
            let ty = self.fresh()?;
            self.push_hole(expr, self.copy_ty(&ty)?)?;
            self.push_audit(self.ast.expr(expr).span, self.copy_ty(&ty)?)?;
            self.push_expr_ty(expr, ty)?;
        }
        Ok(())
    }

    fn dot_candidates(&self, name: &str, recv_ty: &Ty) -> CheckResult<Vec<CallTarget>> {
        self.dot_candidates_for_use(name, recv_ty, ReceiverUse::Any)
    }

    fn dot_candidates_for_use(
        &self,
        name: &str,
        recv_ty: &Ty,
        receiver_use: ReceiverUse,
    ) -> CheckResult<Vec<CallTarget>> {
        let receiver = self.known(recv_ty)?;
        if let Ty::Param(param) = receiver {
            let found = self.requirement_candidates(name, param, receiver_use)?;
            if !found.is_empty() {
                return Ok(found);
            }
        }
        let module = match self.world.json_module {
            Some(json) if self.derived_body => json,
            _ => self.module_id,
        };
        if !matches!(receiver, Ty::Error)
            && let Some(lookups) = self.lookup_dependencies
        {
            lookups.receiver(self.budget, module, name, receiver_use)?;
        }
        let found = self
            .world
            .ufcs_candidates_for_use_in(
                module,
                name,
                &receiver,
                receiver_use,
                &self.param_bounds,
                self.budget,
            )?
            .for_checking();
        materialize::call_targets(self.budget, found)
    }

    fn contextual_receiver_expected(
        &mut self,
        target: CallTarget,
    ) -> CheckResult<Option<(Ty, bool, bool)>> {
        let world = self.world;
        Ok(match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                let Some(first) = info.params.first() else {
                    return Ok(None);
                };
                let args = self.fresh_many(info.bounds.len())?;
                Some((
                    self.instantiate_ty(&first.ty, &args)?,
                    first.nonescaping,
                    first.inout,
                ))
            }
            CallTarget::Builtin(id) => {
                let sig = world.builtin(id);
                let Some(first) = sig.params.first() else {
                    return Ok(None);
                };
                let args = self.fresh_many(sig.generics as usize)?;
                Some((self.instantiate_ty(first, &args)?, false, sig.first_inout))
            }
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => {
                let info = &world.interface_info(interface).requirements[requirement as usize];
                let Some(first) = info.params.first() else {
                    return Ok(None);
                };
                let substitution = self.requirement_substitution(bound)?;
                let expected = match self.instantiate_ty(&first.ty, &substitution) {
                    Ok(expected) => expected,
                    Err(error) => {
                        return Err(retire::reject_owner(self.budget, substitution, error));
                    }
                };
                retire::finish(self.budget, substitution, Ok(()))?;
                Some((expected, first.nonescaping, first.inout))
            }
            _ => None,
        })
    }

    fn finish_method_result(
        &mut self,
        expr: ExprId,
        optional: bool,
        result: Ty,
    ) -> CheckResult<Ty> {
        if optional {
            self.wrap_optional(expr, result)
        } else {
            Ok(result)
        }
    }

    fn method_receiver_is_inout(&self, target: CallTarget) -> CheckResult<bool> {
        self.budget.work(1)?;
        Ok(match target {
            CallTarget::Fn(id) => self
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|param| param.inout),
            CallTarget::Builtin(id) => self.world.builtin(id).first_inout,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.world.interface_info(interface).requirements[requirement as usize]
                .params
                .first()
                .is_some_and(|param| param.inout),
            _ => false,
        })
    }

    /// The requirements named `name` that a bound on type parameter `param`
    /// supplies: the nearest candidates for a call on it.
    fn requirement_candidates(
        &self,
        name: &str,
        param: u32,
        receiver_use: ReceiverUse,
    ) -> CheckResult<Vec<CallTarget>> {
        let mut found = Vec::new();
        let mut capacity = 0;
        for (bound, witness) in self.active_witnesses().iter().enumerate() {
            self.budget.work(1)?;
            if witness.param != param
                || !self
                    .world
                    .requirements_callable_in(witness.interface, self.module_id)
            {
                continue;
            }
            let info = self.world.interface_info(witness.interface);
            for (index, requirement) in info.requirements.iter().enumerate() {
                self.budget.work(1)?;
                if !crate::compiler_control::materialize::text_eq(
                    self.budget,
                    &requirement.name,
                    name,
                )? {
                    continue;
                }
                if !receiver_use.accepts(requirement.params.first().is_some_and(|p| p.inout)) {
                    continue;
                }
                let required = found
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut found, &mut capacity, required)?;
                self.budget.nodes(1)?;
                found.push(CallTarget::Requirement {
                    interface: witness.interface,
                    requirement: index as u32,
                    bound: bound as u32,
                });
            }
        }
        Ok(found)
    }

    /// The requirements named `name` that take no conforming value, which a
    /// bound in scope supplies: a call of one dispatches on the bound alone.
    /// Only `std.json` declares such requirements.
    fn receiverless_requirements(&self, name: &str) -> CheckResult<Vec<CallTarget>> {
        let mut found = Vec::new();
        let mut capacity = 0;
        for (bound, witness) in self.active_witnesses().iter().enumerate() {
            self.budget.work(1)?;
            if !self
                .world
                .requirements_callable_in(witness.interface, self.module_id)
            {
                continue;
            }
            let info = self.world.interface_info(witness.interface);
            for (index, requirement) in info.requirements.iter().enumerate() {
                self.budget.work(1)?;
                let receives = requirement
                    .params
                    .first()
                    .is_some_and(|first| first.ty == Ty::Param(info.generics));
                if receives
                    || !crate::compiler_control::materialize::text_eq(
                        self.budget,
                        &requirement.name,
                        name,
                    )?
                {
                    continue;
                }
                let required = found
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut found, &mut capacity, required)?;
                self.budget.nodes(1)?;
                found.push(CallTarget::Requirement {
                    interface: witness.interface,
                    requirement: index as u32,
                    bound: bound as u32,
                });
            }
        }
        Ok(found)
    }

    /// Whether a call by `name` with these arguments can reach a requirement
    /// of a bound in scope: a bound requires the name, and the call's first
    /// argument is unlabelled or labelled as that requirement's receiver.
    fn requirement_called(&self, name: &str, args: &[ast::Arg]) -> CheckResult<bool> {
        let Some(first) = args.first() else {
            return Ok(false);
        };
        for witness in self.active_witnesses() {
            self.budget.work(1)?;
            if !self
                .world
                .requirements_callable_in(witness.interface, self.module_id)
            {
                continue;
            }
            for requirement in &self.world.interface_info(witness.interface).requirements {
                self.budget.work(1)?;
                if !crate::compiler_control::materialize::text_eq(
                    self.budget,
                    &requirement.name,
                    name,
                )? {
                    continue;
                }
                let receives = match &first.label {
                    None => true,
                    Some(label) => match requirement
                        .params
                        .first()
                        .and_then(|param| param.label.as_deref())
                    {
                        Some(own) => crate::compiler_control::materialize::text_eq(
                            self.budget,
                            own,
                            &label.text,
                        )?,
                        None => false,
                    },
                };
                if receives {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// What a requirement's signature reads through bound `bound`: the
    /// interface's parameters as the bound's arguments, then `Self` as the
    /// bounded parameter.
    fn requirement_substitution(&self, bound: u32) -> CheckResult<Vec<Ty>> {
        let witness = &self.active_witnesses()[bound as usize];
        self.budget.nodes(1)?;
        let mut values = RetirementPermit::new(self.budget, 1)?.create(Vec::new);
        reserve_vec(self.budget, values.as_mut(), &mut 0, witness.args.len() + 1)?;
        for arg in &witness.args {
            self.budget.work(1)?;
            let copy = self.copy_ty(arg)?;
            values.as_mut().push(copy);
        }
        self.budget.work(1)?;
        let receiver = materialize::param_type(self.budget, witness.param)?;
        values.as_mut().push(receiver);
        Ok(values.into_inner())
    }
}
