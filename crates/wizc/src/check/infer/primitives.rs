use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::traits::Trait;
use crate::check::transaction::retire::{Transferred, finish, reject_owner};
use crate::check::types::{InterfaceId, PrepaidTy, Row, Ty};
use crate::check::world::Evidence;
use crate::check::{BodyInfo, CallRes, ClosureInfo, IndexKind, InoutSource, PatRes};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{format_text, reserve_next, reserve_vec, text_eq};
use crate::diagnostics::Diagnostic;
use crate::span::Span;

use super::obligations::CallParam;

use super::{
    CheckResult, Checker, OpaqueNominal, PendingInout, materialize, obligations, resources,
};

impl Checker<'_> {
    pub(super) fn fresh(&mut self) -> CheckResult<Ty> {
        self.unifier.fresh_in(self.budget, &self.resources.unifier)
    }

    pub(super) fn fresh_row(&mut self) -> CheckResult<Row> {
        self.unifier
            .fresh_row_in(self.budget, &self.resources.unifier)
    }

    pub(super) fn fresh_many(&mut self, count: usize) -> CheckResult<Vec<Ty>> {
        self.unifier
            .fresh_many_in(count, self.budget, &self.resources.unifier)
    }

    pub(super) fn mark(&mut self, ty: &Ty) -> CheckResult<()> {
        self.unifier
            .mark_in(ty, self.budget, &self.resources.unifier)
    }

    pub(super) fn settle_uninhabited(&mut self, ty: &Ty) -> CheckResult<()> {
        self.unifier
            .settle_uninhabited_in(ty, self.budget, &self.resources.unifier)
    }

    pub(super) fn unify(&mut self, left: &Ty, right: &Ty) -> CheckResult<Result<(), (Ty, Ty)>> {
        self.unifier
            .unify_in(left, right, self.budget, &self.resources.unifier)
    }

    pub(super) fn unify_compatible(&mut self, left: &Ty, right: &Ty) -> CheckResult<bool> {
        self.unifier
            .is_compatible_in(left, right, self.budget, &self.resources.unifier)
    }

    pub(super) fn shallow(&self, ty: &Ty) -> CheckResult<Ty> {
        self.unifier.shallow_in(ty, self.budget)
    }

    pub(super) fn resolve(&self, ty: &Ty) -> CheckResult<Ty> {
        self.unifier.resolve_in(ty, self.budget)
    }

    pub(super) fn resolve_settled_prepaid(&self, ty: &Ty) -> CheckResult<PrepaidTy> {
        self.unifier.resolve_settled_prepaid_in(ty, self.budget)
    }

    pub(super) fn known(&self, ty: &Ty) -> CheckResult<Ty> {
        self.unifier.known_in(ty, self.budget)
    }

    pub(super) fn is_resolved(&self, ty: &Ty) -> CheckResult<bool> {
        self.unifier.is_resolved_in(ty, self.budget)
    }

    pub(super) fn size_exceeds(&self, ty: &Ty, limit: usize) -> CheckResult<bool> {
        self.unifier.size_exceeds_in(ty, limit, self.budget)
    }

    pub(super) fn join(&self, left: &Ty, right: &Ty) -> CheckResult<Ty> {
        self.unifier.join_in(left, right, self.budget)
    }

    pub(super) fn copy_ty(&self, ty: &Ty) -> CheckResult<Ty> {
        ty.copy_in(self.budget)
    }

    pub(super) fn share_type(&mut self, ty: Ty) -> CheckResult<Ty> {
        if matches!(
            ty,
            Ty::Int
                | Ty::Float
                | Ty::Fixed(_)
                | Ty::Raw(_)
                | Ty::Bool
                | Ty::Str
                | Ty::Bytes
                | Ty::Error
                | Ty::Never
                | Ty::Param(_)
                | Ty::Var(_)
        ) {
            return Ok(ty);
        }
        let result = self
            .unifier
            .intern_in(&ty, self.budget, &self.resources.unifier)?;
        let retirement = ty
            .retirement_work_in(self.budget)
            .and_then(|work| self.budget.work(work))
            .and_then(|()| self.budget.poll());
        drop(ty);
        retirement?;
        Ok(result)
    }

    pub(super) fn copy_tys(&self, values: &[Ty]) -> CheckResult<Vec<Ty>> {
        materialize::copy_tys(self.budget, values)
    }

    pub(super) fn copy_optional_ty(&self, value: Option<&Ty>) -> CheckResult<Option<Ty>> {
        materialize::copy_optional_ty(self.budget, value)
    }

    pub(super) fn instantiate_ty(&mut self, ty: &Ty, args: &[Ty]) -> CheckResult<Ty> {
        let ty = ty.instantiate_in(args, self.budget)?;
        self.share_type(ty)
    }

    pub(super) fn list_of(&mut self, value: Ty) -> CheckResult<Ty> {
        let ty = materialize::list_of(self.budget, value)?;
        self.share_type(ty)
    }

    pub(super) fn map_of(&mut self, key: Ty, value: Ty) -> CheckResult<Ty> {
        let ty = materialize::map_of(self.budget, key, value)?;
        self.share_type(ty)
    }

    pub(super) fn task_of(&mut self, value: Ty) -> CheckResult<Ty> {
        let ty = materialize::task_of(self.budget, value)?;
        self.share_type(ty)
    }

    /// A struct the prelude declares, such as `Restart`; `None` when the check has no prelude.
    pub(super) fn prelude_struct_type(&mut self, name: &str) -> CheckResult<Option<Ty>> {
        let Some(prelude) = self.world.prelude_module else {
            return Ok(None);
        };
        let Some(crate::check::world::TypeDef::Struct(id)) =
            self.world.declared_type(prelude, name)
        else {
            return Ok(None);
        };
        let ty = materialize::struct_type(self.budget, id, Vec::new())?;
        Ok(Some(self.share_type(ty)?))
    }

    pub(super) fn fault_type(&mut self) -> CheckResult<Ty> {
        let ty = materialize::struct_type(self.budget, self.world.fault, Vec::new())?;
        self.share_type(ty)
    }

    pub(super) fn function_type(
        &mut self,
        params: Vec<Ty>,
        result: Ty,
        row: Row,
    ) -> CheckResult<Ty> {
        let ty = materialize::function_type(self.budget, params, result, row)?;
        self.share_type(ty)
    }

    pub(super) fn tuple_type(&mut self, values: Vec<Ty>) -> CheckResult<Ty> {
        let ty = materialize::tuple_type(self.budget, values)?;
        self.share_type(ty)
    }

    pub(super) fn unit_type(&mut self) -> CheckResult<Ty> {
        let ty = materialize::unit_type(self.budget)?;
        self.share_type(ty)
    }

    pub(super) fn option_of(&mut self, value: Ty) -> CheckResult<Ty> {
        let ty = materialize::option_of(self.budget, self.world.option, value)?;
        self.share_type(ty)
    }

    pub(super) fn result_of(&mut self, ok: Ty, err: Ty) -> CheckResult<Ty> {
        let ty = materialize::result_of(self.budget, self.world.result, ok, err)?;
        self.share_type(ty)
    }

    pub(super) fn push_audit(&mut self, span: Span, ty: Ty) -> CheckResult<usize> {
        let prepared = match self
            .audit
            .prepare_push_in(self.budget, &mut self.resources.audit)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        producer.publish(|| (span, ty))
    }

    pub(super) fn push_expr_ty(&mut self, expr: ExprId, ty: Ty) -> CheckResult<usize> {
        let prepared = match self
            .expr_tys
            .prepare_push_in(self.budget, &mut self.resources.expr_tys)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        producer.publish(|| (expr, ty))
    }

    /// A fresh variable that is open through a hole and settles with it.
    pub(super) fn hole_root(&mut self) -> CheckResult<Ty> {
        let ty = self.fresh()?;
        let root = match self.copy_ty(&ty) {
            Ok(root) => root,
            Err(error) => return Err(reject_owner(self.budget, ty, error)),
        };
        match self.push_hole_root(root) {
            Ok(()) => Ok(ty),
            Err(error) => Err(reject_owner(self.budget, ty, error)),
        }
    }

    pub(super) fn push_hole(&mut self, expr: ExprId, ty: Ty) -> CheckResult<()> {
        let prepared = match self
            .holes_found
            .prepare_push_in(self.budget, &mut self.resources.holes_found)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        producer.publish(|| (expr, ty))?;
        Ok(())
    }

    pub(super) fn push_pat_ty(&mut self, pat: PatId, ty: Ty) -> CheckResult<usize> {
        let prepared = match self
            .pat_tys
            .prepare_push_in(self.budget, &mut self.resources.pat_tys)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        producer.publish(|| (pat, ty))
    }

    pub(super) fn empty_inout_sources(&self) -> CheckResult<Vec<InoutSource>> {
        self.budget.nodes(1)?;
        crate::check::transaction::retire::admit(self.budget, 1, Vec::new)
    }

    pub(super) fn push_inout_type(&mut self, call: ExprId, param: u32, ty: Ty) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return finish(self.budget, ty, Ok(()));
        }
        let bounds = materialize::sequence(self.budget, &self.param_bounds, |bounds| {
            bounds.copy_in(self.budget)
        });
        let bounds = match bounds {
            Ok(bounds) => bounds,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let prepared = match self
            .inout_types
            .prepare_push_in(self.budget, &mut self.resources.inout_types)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, (ty, bounds), Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, (ty, bounds), Err(error)),
        };
        producer.publish(|| PendingInout {
            call,
            param,
            ty,
            bounds,
        })?;
        Ok(())
    }

    pub(super) fn push_call_type_args(&mut self, expr: ExprId, args: Vec<Ty>) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return finish(self.budget, args, Ok(()));
        }
        let prepared = match self
            .call_type_args
            .prepare_push_in(self.budget, &mut self.resources.call_type_args)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, args, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, args, Err(error)),
        };
        producer.publish(|| (expr, args))?;
        Ok(())
    }

    pub(super) fn push_discarded_obligation(&mut self, ty: Ty, span: Span) -> CheckResult<()> {
        self.obligations
            .push_discarded(ty, span, self.budget, &mut self.resources.obligations)
    }

    pub(super) fn push_interpolation_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        format: Option<ast::FormatSpec>,
    ) -> CheckResult<()> {
        self.obligations.push_interpolation(
            ty,
            span,
            format,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_map_key_obligation(&mut self, ty: Ty, span: Span) -> CheckResult<()> {
        self.obligations
            .push_map_key(ty, span, self.budget, &mut self.resources.obligations)
    }

    pub(super) fn push_set_element_obligation(&mut self, ty: Ty, span: Span) -> CheckResult<()> {
        self.obligations
            .push_set_element(ty, span, self.budget, &mut self.resources.obligations)
    }

    pub(super) fn push_operator_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        operator: obligations::Operator,
    ) -> CheckResult<()> {
        self.obligations.push_operator(
            ty,
            span,
            operator,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_unreached_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        message: &str,
    ) -> CheckResult<()> {
        self.obligations.push_unreached(
            ty,
            span,
            message,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_copyable_obligation(
        &mut self,
        ty: Ty,
        at: CallParam,
        why: &str,
        help: &str,
    ) -> CheckResult<()> {
        self.obligations.push_copyable(
            ty,
            at,
            why,
            help,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_bound_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        wanted: Trait,
        why: &str,
    ) -> CheckResult<()> {
        self.obligations.push_bound(
            ty,
            span,
            wanted,
            why,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_interface_obligation(
        &mut self,
        ty: Ty,
        args: Vec<Ty>,
        interface: InterfaceId,
        at: CallParam,
        why: &str,
    ) -> CheckResult<()> {
        let mut parts = Vec::new();
        reserve_vec(self.budget, &mut parts, &mut 0, args.len() + 1)?;
        parts.push(ty);
        for arg in args {
            self.budget.work(1)?;
            parts.push(arg);
        }
        let tuple = materialize::tuple_type(self.budget, parts)?;
        self.obligations.push_interface(
            tuple,
            at,
            interface,
            why,
            self.budget,
            &mut self.resources.obligations,
        )
    }

    pub(super) fn push_diagnostic(
        &mut self,
        diagnostic: Transferred<Diagnostic>,
    ) -> CheckResult<()> {
        resources::capacity(&self.table_storage.diagnostics, |capacity| {
            self.tables
                .prepare_push_in(
                    self.budget,
                    |tables| &mut tables.diagnostics,
                    &mut self.resources.tables,
                    capacity,
                )?
                .publish_transferred(diagnostic)
        })
    }

    pub(super) fn push_diagnostic_with(
        &mut self,
        make: impl FnOnce() -> CheckResult<Transferred<Diagnostic>>,
    ) -> CheckResult<()> {
        resources::capacity(&self.table_storage.diagnostics, |capacity| {
            self.tables
                .prepare_push_in(
                    self.budget,
                    |tables| &mut tables.diagnostics,
                    &mut self.resources.tables,
                    capacity,
                )?
                .try_publish_transferred(make)?;
            Ok(())
        })
    }

    pub(super) fn extend_diagnostics(
        &mut self,
        diagnostics: Transferred<Vec<Diagnostic>>,
    ) -> CheckResult<()> {
        let count = diagnostics.as_ref().len();
        resources::capacity(&self.table_storage.diagnostics, |capacity| {
            self.tables
                .prepare_extend_in(
                    self.budget,
                    |tables| &mut tables.diagnostics,
                    count,
                    &mut self.resources.tables,
                    capacity,
                )?
                .publish_transferred(diagnostics)
        })
    }

    pub(super) fn set_loop_depth(&mut self, depth: u32) -> CheckResult<()> {
        let budget = self.budget;
        self.bodies.modify_in(
            |bodies| &mut bodies.last_mut().expect("body").loop_depth,
            |current| {
                budget.work(2)?;
                *current = depth;
                Ok(())
            },
            self.budget,
            &mut self.resources.bodies,
        )
    }

    pub(super) fn insert_call_resolution(
        &mut self,
        key: ExprId,
        value: CallRes,
    ) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return finish(self.budget, value, Ok(()));
        }
        self.tables.insert_in(
            |tables| &mut tables.call_resolutions,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.call_resolutions,
        )
    }

    pub(super) fn insert_field_resolution(&mut self, key: ExprId, value: u32) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.field_resolutions,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.field_resolutions,
        )
    }

    pub(super) fn insert_index_kind(&mut self, key: ExprId, value: IndexKind) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.index_kind,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.index_kind,
        )
    }

    pub(super) fn insert_pattern_resolution(
        &mut self,
        key: PatId,
        value: PatRes,
    ) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.pattern_resolutions,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.pattern_resolutions,
        )
    }

    pub(super) fn insert_body_info(&mut self, key: ExprId, value: BodyInfo) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.bodies,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.bodies,
        )
    }

    pub(super) fn insert_closure_info(
        &mut self,
        key: ExprId,
        value: ClosureInfo,
    ) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.closures,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.closures,
        )
    }

    pub(super) fn insert_dictionaries(
        &mut self,
        key: ExprId,
        value: Vec<Evidence>,
    ) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return finish(self.budget, value, Ok(()));
        }
        self.tables.insert_in(
            |tables| &mut tables.dictionaries,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.dictionaries,
        )
    }

    pub(super) fn insert_opt_flatten(&mut self, key: ExprId, value: bool) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.opt_flatten,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.opt_flatten,
        )
    }

    fn push_hole_root(&mut self, root: Ty) -> CheckResult<()> {
        let prepared = match self
            .hole_roots
            .prepare_push_in(self.budget, &mut self.resources.hole_roots)
        {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, root, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, root, Err(error)),
        };
        producer.publish(|| root)?;
        Ok(())
    }
}

pub(super) fn absent_value_in(
    budget: &dyn Budget,
    name: &str,
) -> CheckResult<Option<&'static str>> {
    for spelling in ["null", "nil", "undefined"] {
        budget.work(1)?;
        if name.len() != spelling.len() {
            continue;
        }
        let mut same = true;
        for index in 0..name.len() {
            budget.work(2)?;
            if !name.as_bytes()[index].eq_ignore_ascii_case(&spelling.as_bytes()[index]) {
                same = false;
                break;
            }
        }
        if same {
            return Ok(Some(
                ". Wizzy has no null: an absent value is `None`, and a type that may be absent is `Option<T>`",
            ));
        }
    }
    Ok(None)
}

pub(super) fn contains_nominal_in(
    budget: &dyn Budget,
    ty: &Ty,
    wanted: OpaqueNominal,
) -> CheckResult<bool> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push(budget, &mut pending, &mut capacity, ty)?;
    while let Some(ty) = pending.pop() {
        budget.work(1)?;
        match ty {
            Ty::Struct(id, _) if matches!(wanted, OpaqueNominal::Struct(wanted) if *id == wanted) =>
            {
                return Ok(true);
            }
            Ty::Enum(id, _) if matches!(wanted, OpaqueNominal::Enum(wanted) if *id == wanted) => {
                return Ok(true);
            }
            _ => {
                for child in ty.children() {
                    push(budget, &mut pending, &mut capacity, child)?;
                }
            }
        }
    }
    Ok(false)
}

pub(super) fn push_node<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> CheckResult<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    reserve_next(budget, values, capacity)?;
    values.push(value);
    Ok(())
}

pub(super) fn push<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> CheckResult<()> {
    budget.work(1)?;
    reserve_next(budget, values, capacity)?;
    values.push(value);
    Ok(())
}

pub(super) fn named<T>(
    budget: &dyn Budget,
    values: &[(String, T)],
    wanted: &str,
) -> CheckResult<Option<usize>> {
    for (index, (name, _)) in values.iter().enumerate() {
        budget.work(1)?;
        if text_eq(budget, name, wanted)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

pub(super) fn reserved_in(budget: &dyn Budget, name: &str) -> CheckResult<bool> {
    budget.lookup(name.len() as u64)?;
    Ok(matches!(
        crate::syntax::token::keyword(name),
        Some(crate::syntax::token::TokenKind::Reserved)
    ))
}

pub(super) fn const_allowed(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::Name(_)
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Chain { .. }
            | ExprKind::Range { .. }
            | ExprKind::Tuple(_)
            | ExprKind::List(_)
            | ExprKind::MapLit(_)
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::Missing(_)
    )
}

pub(super) fn plural_in(budget: &dyn Budget, count: usize, noun: &str) -> CheckResult<String> {
    budget.work(1)?;
    format_text(
        budget,
        format_args!("{count} {noun}{}", if count == 1 { "" } else { "s" }),
    )
}

pub(super) fn ordinal_in(budget: &dyn Budget, count: usize) -> CheckResult<String> {
    budget.work(2)?;
    let suffix = match (count % 10, count % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format_text(budget, format_args!("{count}{suffix}"))
}
