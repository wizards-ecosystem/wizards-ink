use super::resources::{ScopeBindings, TableStorage};
use super::{BodyCtx, CaptureInfo, CaptureKey, CheckResult, LocalInfo};
use crate::check::transaction::retire::{Publication, Retirement, add, record};
use crate::check::{
    ArgSource, Binding, BodyInfo, CallRes, CallTarget, CaptureSource, ClosureInfo, Hole, IndexKind,
    InoutSource, MarkedName, ModuleTables, NameRes, PatRes, StorageRoot, Ty, linear,
    world::Evidence,
};
use crate::compiler_control::materialize::Budget;

macro_rules! fixed {
    ($($ty:ty),* $(,)?) => {$(
        impl Retirement for $ty {
            fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
                record(budget, [])
            }
        }
    )*};
}

fixed!(
    NameRes,
    MarkedName,
    super::resources::ScopeBinding,
    StorageRoot,
    CallTarget,
    ArgSource,
    IndexKind,
    CaptureSource,
    Evidence
);

impl crate::check::transaction::retire::FixedRetirement for super::resources::ScopeBinding {
    const RETIREMENT_WORK: u64 = 1;
}

impl Retirement for crate::check::types::Row {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        add(budget, record(budget, [])?, self.retirement_work() as u64)
    }
}

impl Retirement for TableStorage {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        budget.work(1)?;
        let mut work = 1;
        for storage in self.map_storages() {
            work = add(budget, work, storage.retirement_work_in(budget)?)?;
        }
        Ok(work)
    }
}

impl Retirement for LocalInfo {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.ty])
    }
}

impl Retirement for CaptureInfo {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.key, &self.ty])
    }
}

impl Retirement for super::BoundWitness {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.args])
    }
}

impl Retirement for CaptureKey {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        match self {
            Self::Name(name) => name.retirement_work_in(budget),
            Self::Dictionary(_) => record(budget, []),
        }
    }
}

impl Retirement for ScopeBindings {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.entries])
    }
}

impl Retirement for BodyCtx {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(
            budget,
            [
                &self.ret,
                &self.locals,
                &self.scopes,
                &self.captures,
                &self.cells,
                &self.capture_cells,
            ],
        )
    }
}

impl Retirement for Hole {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.ty as &dyn Retirement, &self.expected])
    }
}

impl Retirement for Binding {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.name, &self.ty])
    }
}

impl Retirement for CallRes {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.args as &dyn Retirement, &self.inout_sources])
    }
}

impl Retirement for InoutSource {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.ty])
    }
}

impl Retirement for PatRes {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        match self {
            Self::Binding(_) => record(budget, []),
            Self::Variant { fields, .. } | Self::Struct { fields, .. } => record(budget, [fields]),
        }
    }
}

impl Retirement for BodyInfo {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(
            budget,
            [
                &self.slot_tys as &dyn Retirement,
                &self.param_bounds,
                &self.cells,
                &self.entry_captures,
            ],
        )
    }
}

impl Retirement for ClosureInfo {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.captures, &self.capture_cells])
    }
}

impl Retirement for linear::Drop {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.moved, &self.ty])
    }
}

impl Retirement for ModuleTables {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        let Self {
            diagnostics,
            name_res,
            marked_names,
            storage_roots,
            call_res,
            call_type_args,
            dictionaries,
            field_res,
            index_kind,
            pat_res,
            iter_slots,
            bodies,
            closures,
            opt_flatten,
            float_exprs,
            hole_owed,
            linear_exprs,
            linear_temps,
            linear_pats,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
            bindings,
            holes,
            fn_flows,
            expr_tys,
            pat_tys,
        } = self;
        record(
            budget,
            [
                diagnostics,
                name_res,
                marked_names,
                storage_roots,
                call_res,
                call_type_args,
                dictionaries,
                field_res,
                index_kind,
                pat_res,
                iter_slots,
                bodies,
                closures,
                opt_flatten,
                float_exprs,
                hole_owed,
                linear_exprs,
                linear_temps,
                linear_pats,
                drops,
                unwind_drops,
                pre_call_drops,
                writeback_drops,
                bindings,
                holes,
                fn_flows,
                expr_tys,
                pat_tys,
            ],
        )
    }
}

impl Publication for Ty {
    const ADMISSION_WORK: u64 = 1;
}

impl Publication for (crate::span::Span, Ty) {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for (crate::ast::ExprId, Ty) {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for (crate::ast::PatId, Ty) {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for (crate::ast::ExprId, Vec<Ty>) {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for LocalInfo {
    const ADMISSION_WORK: u64 = 1;
}

impl Publication for ScopeBindings {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for CaptureInfo {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for BodyCtx {
    const ADMISSION_WORK: u64 = 5;
}

impl Publication for Binding {
    const ADMISSION_WORK: u64 = 2;
}

impl Publication for Hole {
    const ADMISSION_WORK: u64 = 1;
}

impl Retirement for super::PendingInout {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        record(budget, [&self.ty as &dyn Retirement, &self.bounds])
    }
}

impl Publication for super::PendingInout {
    const ADMISSION_WORK: u64 = 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::Ty;
    use crate::compiler_control::{CompilerControl, CompilerProfile};
    use crate::span::Span;

    #[test]
    fn table_retirement_counts_owned_payloads_without_scanning_text() {
        let control = CompilerControl::new(CompilerProfile::default());
        let mut tables = ModuleTables::default();
        assert_eq!(tables.retirement_work_in(&control).unwrap(), 29);
        tables.bindings.push(Binding {
            name: "ordinary name".into(),
            ty: Ty::Int,
            decl: Span::new(0, 1),
            visible_from: 0,
            over: Span::new(0, 1),
            assignable: false,
            is_param: false,
        });
        assert_eq!(tables.retirement_work_in(&control).unwrap(), 32);
        tables.bindings[0].name = "a different ordinary name".into();
        assert_eq!(tables.retirement_work_in(&control).unwrap(), 32);
        tables.bindings[0].ty = Ty::List(Box::new(Ty::Bool));
        assert_eq!(tables.retirement_work_in(&control).unwrap(), 34);
        assert_eq!(tables.bindings[0].name, "a different ordinary name");
    }
}
