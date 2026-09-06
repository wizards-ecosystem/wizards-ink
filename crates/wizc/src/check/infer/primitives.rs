use super::*;

impl Checker<'_> {
    pub(super) fn fresh(&mut self) -> CheckResult<Ty> {
        self.u.fresh_in(self.budget, &self.resources.unifier)
    }
    pub(super) fn fresh_many(&mut self, count: usize) -> CheckResult<Vec<Ty>> {
        self.u
            .fresh_many_in(count, self.budget, &self.resources.unifier)
    }
    pub(super) fn mark(&mut self, ty: &Ty) -> CheckResult<()> {
        self.u.mark_in(ty, self.budget, &self.resources.unifier)
    }
    pub(super) fn unify(&mut self, left: &Ty, right: &Ty) -> CheckResult<Result<(), (Ty, Ty)>> {
        self.u
            .unify_in(left, right, self.budget, &self.resources.unifier)
    }
    pub(super) fn shallow(&self, ty: &Ty) -> CheckResult<Ty> {
        self.u.shallow_in(ty, self.budget)
    }
    pub(super) fn resolve(&self, ty: &Ty) -> CheckResult<Ty> {
        self.u.resolve_in(ty, self.budget)
    }
    pub(super) fn known(&self, ty: &Ty) -> CheckResult<Ty> {
        self.u.known_in(ty, self.budget)
    }
    pub(super) fn is_resolved(&self, ty: &Ty) -> CheckResult<bool> {
        self.u.is_resolved_in(ty, self.budget)
    }
    pub(super) fn size_exceeds(&self, ty: &Ty, limit: usize) -> CheckResult<bool> {
        self.u.size_exceeds_in(ty, limit, self.budget)
    }
    pub(super) fn join(&self, left: &Ty, right: &Ty) -> CheckResult<Ty> {
        self.u.join_in(left, right, self.budget)
    }
    pub(super) fn copy_ty(&self, ty: &Ty) -> CheckResult<Ty> {
        ty.copy_in(self.budget)
    }
    pub(super) fn copy_tys(&self, values: &[Ty]) -> CheckResult<Vec<Ty>> {
        materialize::copy_tys(self.budget, values)
    }
    pub(super) fn copy_optional_ty(&self, value: Option<&Ty>) -> CheckResult<Option<Ty>> {
        materialize::copy_optional_ty(self.budget, value)
    }
    pub(super) fn instantiate_ty(&self, ty: &Ty, args: &[Ty]) -> CheckResult<Ty> {
        ty.instantiate_in(args, self.budget)
    }
    pub(super) fn list_of(&self, value: Ty) -> CheckResult<Ty> {
        materialize::list_of(self.budget, value)
    }
    pub(super) fn map_of(&self, key: Ty, value: Ty) -> CheckResult<Ty> {
        materialize::map_of(self.budget, key, value)
    }
    pub(super) fn task_of(&self, value: Ty) -> CheckResult<Ty> {
        materialize::task_of(self.budget, value)
    }
    pub(super) fn function_type(&self, params: Vec<Ty>, result: Ty) -> CheckResult<Ty> {
        materialize::function_type(self.budget, params, result)
    }
    pub(super) fn tuple_type(&self, values: Vec<Ty>) -> CheckResult<Ty> {
        materialize::tuple_type(self.budget, values)
    }
    pub(super) fn option_of(&self, value: Ty) -> CheckResult<Ty> {
        materialize::option_of(self.budget, self.world.option, value)
    }
    pub(super) fn result_of(&self, ok: Ty, err: Ty) -> CheckResult<Ty> {
        materialize::result_of(self.budget, self.world.result, ok, err)
    }
    pub(super) fn push_audit(&mut self, span: Span, ty: Ty) -> CheckResult<usize> {
        self.audit
            .push_in(self.budget, &mut self.resources.audit, (span, ty))
    }
    pub(super) fn push_expr_ty(&mut self, expr: ExprId, ty: Ty) -> CheckResult<usize> {
        self.expr_tys
            .push_in(self.budget, &mut self.resources.expr_tys, (expr, ty))
    }
    pub(super) fn push_hole(&mut self, expr: ExprId, ty: Ty) -> CheckResult<()> {
        self.holes_found
            .push_in(self.budget, &mut self.resources.holes_found, (expr, ty))?;
        Ok(())
    }
    pub(super) fn push_pat_ty(&mut self, pat: PatId, ty: Ty) -> CheckResult<usize> {
        self.pat_tys
            .push_in(self.budget, &mut self.resources.pat_tys, (pat, ty))
    }
    pub(super) fn push_call_type_args(&mut self, expr: ExprId, args: Vec<Ty>) -> CheckResult<()> {
        self.call_type_args.push_in(
            self.budget,
            &mut self.resources.call_type_args,
            (expr, args),
        )?;
        Ok(())
    }
    pub(super) fn push_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        requirement: Requirement,
    ) -> CheckResult<()> {
        self.obligations.push(
            ty,
            span,
            requirement,
            self.budget,
            &mut self.resources.obligations,
        )
    }
    pub(super) fn push_diagnostic(&mut self, diagnostic: Diagnostic) -> CheckResult<()> {
        resources::capacity(&self.table_storage.diagnostics, |capacity| {
            self.tables.push_in(
                |tables| &mut tables.diagnostics,
                diagnostic,
                self.budget,
                &mut self.resources.tables,
                capacity,
            )
        })
    }
    pub(super) fn extend_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) -> CheckResult<()> {
        resources::capacity(&self.table_storage.diagnostics, |capacity| {
            self.tables.extend_in(
                |tables| &mut tables.diagnostics,
                diagnostics,
                self.budget,
                &mut self.resources.tables,
                capacity,
            )
        })
    }
    pub(super) fn set_loop_depth(&mut self, depth: u32) -> CheckResult<()> {
        let budget = self.budget;
        self.bodies.update_in(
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
    pub(super) fn insert_call_res(&mut self, key: ExprId, value: CallRes) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.call_res,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.call_res,
        )
    }
    pub(super) fn insert_field_res(&mut self, key: ExprId, value: u32) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.field_res,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.field_res,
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
    pub(super) fn insert_pat_res(&mut self, key: PatId, value: PatRes) -> CheckResult<()> {
        self.tables.insert_in(
            |tables| &mut tables.pat_res,
            key,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.pat_res,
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
}
