use std::collections::HashMap;
use std::hash::Hash;

use crate::check::transaction::copy::BeforeImage;
use crate::check::transaction::{MapStorage, retire};
use crate::check::types::{Row, Ty, with_display_in};
use crate::check::world::BoundWitness;
use crate::check::world::{BoundScope, Entailment};
use crate::check::{CallTarget, InoutMode, InoutSource, ModuleTables};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{copy_text, format_text, reserve_set, reserve_vec};
use crate::compiler_control::{CompilerError, diagnostics as controlled_diagnostics};
use wizir::ids::ExprId;
use wizir::span::Span;

use super::obligations::Phase;
use super::primitives::push;
use super::{CheckResult, Checker, PendingInout, materialize, resources};

impl Checker<'_> {
    pub(super) fn publish_inout_source(&mut self, pending: PendingInout) -> CheckResult<()> {
        let result = (|| {
            self.budget.work(1)?;
            let ty = self.resolve(&pending.ty)?;
            let linear =
                self.world
                    .is_linear_in(self.budget, self.module_id, &ty, &pending.bounds)?;
            self.budget.lookup(4)?;
            let resolution = self
                .tables
                .call_resolutions
                .get(&pending.call)
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?;
            let mut resolution = resolution.copy_in(self.budget)?;
            let required = resolution
                .inout_sources
                .len()
                .checked_add(1)
                .ok_or_else(|| self.budget.overflow_error())?;
            reserve_vec(self.budget, &mut resolution.inout_sources, &mut 0, required)?;
            let source = retire::admit(self.budget, 1, || InoutSource {
                param: pending.param,
                mode: if linear {
                    InoutMode::Move
                } else {
                    InoutMode::Copy
                },
                ty,
            })?;
            resolution.inout_sources.push(source);
            self.insert_call_resolution(pending.call, resolution)?;
            Ok(())
        })();
        retire::finish(self.budget, pending, result)
    }

    pub(super) fn finish(mut self) -> CheckResult<ModuleTables> {
        self.assert_settled();
        self.probes.assert_finished();
        for pending in std::mem::take(&mut self.conversions) {
            self.settle_conversion(pending)?;
        }
        for check in std::mem::take(&mut self.row_checks) {
            self.settle_row_check(&check)?;
        }
        for flow in std::mem::take(&mut self.flows) {
            self.publish_flow(flow)?;
        }
        self.publish_holes(0)?;
        let obligations = std::mem::take(&mut self.obligations);
        for phase in Phase::FINALIZATION {
            self.budget.work(1)?;
            let diagnostics = obligations.diagnostics(self.obligation_context(), 0, phase)?;
            self.extend_diagnostics(diagnostics)?;
        }
        self.settle_hole_owed(0, 0)?;

        self.report_uninferred()?;
        self.publish_call_type_args()?;
        for pending in std::mem::take(&mut self.inout_types) {
            self.publish_inout_source(pending)?;
        }
        self.publish_expr_types()?;
        self.publish_binding_types()?;
        self.publish_pat_types()?;
        self.publish_slot_types()?;
        let retirement = self.unifier.retirement_work_in(self.budget)?;
        self.budget.work(retirement)?;
        self.budget.poll()?;
        Ok(self.tables.into_inner())
    }

    pub(super) fn publish_holes(&mut self, from: usize) -> CheckResult<()> {
        for index in from..self.holes_found.len() {
            self.budget.work(1)?;
            let expr = self.holes_found[index].0;
            let ty = self.copy_ty(&self.holes_found[index].1)?;
            let span = self.ast.expr(expr).span;
            let shown = self.known(&ty)?;
            let resolved = self.resolve(&ty)?;
            let expected = if matches!(shown, Ty::Var(_) | Ty::Error) {
                None
            } else {
                let named = crate::check::types::WithParams {
                    names: self.world,
                    params: &self.generic_names,
                };
                Some(with_display_in(&shown, &named, self.budget, |text| {
                    copy_text(self.budget, text)
                })?)
            };
            let diagnostic = match &expected {
                None => retire::diagnostic(
                    self.budget,
                    crate::diagnostics::Severity::Warning,
                    "hole",
                    span,
                    format_args!(
                        "nothing here says what `???` should be: annotate it, or fill in enough \
                         around it that the compiler can tell"
                    ),
                )?,
                Some(text) => retire::diagnostic(
                    self.budget,
                    crate::diagnostics::Severity::Warning,
                    "hole",
                    span,
                    format_args!("`???` here is {text}"),
                )?,
            };
            let diagnostic = diagnostic.try_continue(self.budget, |diagnostic| {
                let edits = controlled_diagnostics::new_edits(self.budget)?;
                let mut fixit_capacity = 0;
                controlled_diagnostics::push_fixit(
                    self.budget,
                    diagnostic,
                    &mut fixit_capacity,
                    format_args!("ask what fits with `wzi query fits --file PATH --line LINE --column COLUMN`"),
                    edits,
                    crate::diagnostics::Applicability::MaybeIncorrect,
                )
            })?;
            self.push_diagnostic(diagnostic)?;
            let budget = self.budget;
            resources::capacity(&self.table_storage.holes, |capacity| {
                let prepared = match self.tables.prepare_push_in(
                    budget,
                    |tables| &mut tables.holes,
                    &mut self.resources.tables,
                    capacity,
                ) {
                    Ok(prepared) => prepared,
                    Err(error) => return retire::finish(budget, (resolved, expected), Err(error)),
                };
                let producer = match prepared.producer() {
                    Ok(producer) => producer,
                    Err(error) => return retire::finish(budget, (resolved, expected), Err(error)),
                };
                producer.publish(|| crate::check::Hole {
                    expr,
                    span,
                    ty: resolved,
                    expected,
                })
            })?;
            retire_ty(self.budget, &shown)?;
            retire_ty(self.budget, &ty)?;
        }

        Ok(())
    }

    pub(super) fn settle_hole_owed(&mut self, holes: usize, roots: usize) -> CheckResult<()> {
        let mut open = Vec::new();
        let mut capacity = 0;
        let found = self.holes_found.len() - holes;
        let count = found + self.hole_roots.len() - roots;
        if count > 0 {
            for index in 0..self.expr_tys.len() {
                self.budget.work(1)?;
                if matches!(self.shallow(&self.expr_tys[index].1)?, Ty::Var(_)) {
                    push(self.budget, &mut open, &mut capacity, index)?;
                }
            }
            for index in 0..count {
                self.budget.work(1)?;
                let ty = match index.checked_sub(found) {
                    None => self.copy_ty(&self.holes_found[holes + index].1)?,
                    Some(root) => self.copy_ty(&self.hole_roots[roots + root])?,
                };
                self.settle_uninhabited(&ty)?;
                retire_ty(self.budget, &ty)?;
            }
        }
        for index in open {
            self.budget.work(1)?;
            if matches!(self.shallow(&self.expr_tys[index].1)?, Ty::Never) {
                let expr = self.expr_tys[index].0;
                self.budget.lookup(0)?;
                let new = !self.tables.hole_owed.contains(&expr);
                if new {
                    self.budget.nodes(1)?;
                }
                resources::capacity(&self.table_storage.hole_owed, |capacity| {
                    let values = &mut self.tables.finalized().hole_owed;
                    let required = values
                        .len()
                        .checked_add(usize::from(new))
                        .ok_or_else(|| self.budget.overflow_error())?;
                    reserve_set(self.budget, values, capacity, required)
                })?;
                self.budget.lookup(0)?;
                self.tables.finalized().hole_owed.insert(expr);
            }
        }

        Ok(())
    }

    fn report_uninferred(&mut self) -> CheckResult<()> {
        let mut reported: Vec<Span> = Vec::new();
        let mut capacity = 0;
        for (span, ty) in std::mem::take(&mut self.audit) {
            self.budget.work(1)?;
            if !self.is_resolved(&ty)? {
                let mut contained = false;
                for previous in &reported {
                    self.budget.work(1)?;
                    if span.start <= previous.start && previous.end <= span.end {
                        contained = true;
                        break;
                    }
                }
                if !contained {
                    push(self.budget, &mut reported, &mut capacity, span)?;
                    self.error(
                        "cannot-infer",
                        span,
                        "the type here can't be inferred: annotate it",
                    )?;
                }
                // Reported once: every later use of the same value is settled.
                self.mark(&ty)?;
            }
            retire_ty(self.budget, &ty)?;
        }

        Ok(())
    }

    fn publish_call_type_args(&mut self) -> CheckResult<()> {
        for (expr, args) in std::mem::take(&mut self.call_type_args) {
            self.budget.work(1)?;
            let resolved = materialize::sequence(self.budget, &args, |ty| self.resolve(ty))?;
            if !self.tables.dictionaries.is_empty() {
                self.settle_dictionaries(expr, &args, &resolved)?;
            }
            insert_final(
                self.budget,
                &self.table_storage.call_type_args,
                &mut self.tables.finalized().call_type_args,
                expr,
                resolved,
                |old| retire_tys(self.budget, old),
            )?;
            retire_tys(self.budget, &args)?;
        }

        Ok(())
    }

    fn publish_expr_types(&mut self) -> CheckResult<()> {
        for (expr, unresolved) in std::mem::take(&mut self.expr_tys) {
            self.budget.work(1)?;
            let ty = self.resolve(&unresolved)?;
            let copied = self.copy_ty(&ty)?;
            insert_final(
                self.budget,
                &self.table_storage.expr_tys,
                &mut self.tables.finalized().expr_tys,
                expr,
                copied,
                |old| retire_ty(self.budget, old),
            )?;
            if matches!(ty, Ty::Float) {
                self.budget.lookup(0)?;
                let new = !self.tables.float_exprs.contains(&expr);
                if new {
                    self.budget.nodes(1)?;
                }
                resources::capacity(&self.table_storage.float_exprs, |capacity| {
                    let values = &mut self.tables.finalized().float_exprs;
                    let required = values
                        .len()
                        .checked_add(usize::from(new))
                        .ok_or_else(|| self.budget.overflow_error())?;
                    reserve_set(self.budget, values, capacity, required)
                })?;
                self.budget.lookup(0)?;
                self.tables.finalized().float_exprs.insert(expr);
            }
            self.budget.poll()?;
            if self
                .world
                .is_linear_in(self.budget, self.module_id, &ty, &self.param_bounds)?
            {
                insert_final(
                    self.budget,
                    &self.table_storage.linear_exprs,
                    &mut self.tables.finalized().linear_exprs,
                    expr,
                    ty,
                    |old| retire_ty(self.budget, old),
                )?;
            } else {
                retire_ty(self.budget, &ty)?;
            }
            retire_ty(self.budget, &unresolved)?;
        }

        Ok(())
    }

    fn publish_binding_types(&mut self) -> CheckResult<()> {
        for index in self.bindings_start..self.tables.bindings.len() {
            self.budget.work(1)?;
            let ty = self.resolve(&self.tables.bindings[index].ty)?;
            retire_ty(self.budget, &self.tables.bindings[index].ty)?;
            self.tables.finalized().bindings[index].ty = ty;
        }

        Ok(())
    }

    /// A body's slot types as finally settled: a closure's parameter can be fixed after it closes.
    fn publish_slot_types(&mut self) -> CheckResult<()> {
        for key in std::mem::take(&mut self.body_keys) {
            self.budget.lookup(4)?;
            let unresolved = std::mem::take(
                &mut self
                    .tables
                    .finalized()
                    .bodies
                    .get_mut(&key)
                    .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
                    .slot_tys,
            );
            let resolved = materialize::sequence(self.budget, &unresolved, |ty| self.resolve(ty))?;
            retire_tys(self.budget, &unresolved)?;
            self.budget.lookup(4)?;
            self.tables
                .finalized()
                .bodies
                .get_mut(&key)
                .ok_or_else(|| self.budget.stop_error(CompilerError::Invalidated))?
                .slot_tys = resolved;
        }
        Ok(())
    }

    fn publish_pat_types(&mut self) -> CheckResult<()> {
        for (pat, unresolved) in std::mem::take(&mut self.pat_tys) {
            self.budget.work(1)?;
            let ty = self.resolve(&unresolved)?;
            let copied = self.copy_ty(&ty)?;
            insert_final(
                self.budget,
                &self.table_storage.pat_tys,
                &mut self.tables.finalized().pat_tys,
                pat,
                copied,
                |old| retire_ty(self.budget, old),
            )?;
            self.budget.poll()?;
            if self
                .world
                .is_linear_in(self.budget, self.module_id, &ty, &self.param_bounds)?
            {
                insert_final(
                    self.budget,
                    &self.table_storage.linear_pats,
                    &mut self.tables.finalized().linear_pats,
                    pat,
                    ty,
                    |old| retire_ty(self.budget, old),
                )?;
            } else {
                retire_ty(self.budget, &ty)?;
            }
            retire_ty(self.budget, &unresolved)?;
        }

        Ok(())
    }

    /// `written` are the call's type arguments as inference left them, and `type_args` the same resolved.
    fn settle_dictionaries(
        &mut self,
        expr: ExprId,
        written: &[Ty],
        type_args: &[Ty],
    ) -> CheckResult<()> {
        self.budget.lookup(0)?;
        if !self
            .tables
            .dictionaries
            .get(&expr)
            .is_some_and(Vec::is_empty)
        {
            return Ok(());
        }
        self.budget.lookup(0)?;
        let Some(CallTarget::Fn(id)) = self
            .tables
            .call_resolutions
            .get(&expr)
            .map(|resolution| resolution.target)
        else {
            return Ok(());
        };
        let world = self.world;
        let info = world.fn_info(id);
        let mut found = Vec::new();
        let mut capacity = 0;
        for witness in &info.witnesses {
            self.budget.work(1)?;
            if let Some(lookups) = self.lookup_dependencies {
                lookups.interface(self.budget, witness.interface)?;
            }
            let subject = &type_args[witness.param as usize];
            let args = materialize::instantiate_tys(self.budget, &witness.args, type_args)?;
            let answer = world.entails_in(
                self.budget,
                subject,
                witness.interface,
                &args,
                BoundScope {
                    traits: &self.param_bounds,
                    interfaces: self.active_witnesses(),
                },
            )?;
            retire_tys(self.budget, &args)?;
            let steps = match answer {
                Entailment::Holds(steps) => steps,
                // The call's own obligation reports a missing conformance.
                Entailment::Missing => return Ok(()),
                // A parameter whose type was refused leaves an unknown that its report explains.
                Entailment::Unknown
                    if info
                        .params
                        .iter()
                        .any(|param| matches!(param.ty, Ty::Error)) =>
                {
                    return Ok(());
                }
                Entailment::Unknown => {
                    return self.report_unsettled_witness(expr, &info.name, witness, written);
                }
            };
            let required = found
                .len()
                .checked_add(steps.len())
                .ok_or_else(|| self.budget.overflow_error())?;
            reserve_vec(self.budget, &mut found, &mut capacity, required)?;
            for step in &steps {
                self.budget.work(1)?;
                found.push(*step);
            }
            self.budget.work(1)?;
            drop(steps);
        }
        insert_final(
            self.budget,
            &self.table_storage.dictionaries,
            &mut self.tables.finalized().dictionaries,
            expr,
            found,
            |old| {
                let work = retire::Retirement::retirement_work_in(old, self.budget)?;
                self.budget.work(work)
            },
        )
    }

    fn report_unsettled_witness(
        &mut self,
        expr: ExprId,
        callee: &str,
        witness: &BoundWitness,
        written: &[Ty],
    ) -> CheckResult<()> {
        // An earlier error explains an error type; an unsettled inference variable has no other report.
        let mut unresolved = !self.is_resolved(&written[witness.param as usize])?;
        let parts = materialize::instantiate_tys(self.budget, &witness.args, written)?;
        for part in &parts {
            self.budget.work(1)?;
            unresolved |= !self.is_resolved(part)?;
        }
        retire_tys(self.budget, &parts)?;
        if unresolved {
            let interface = &self.world.interface_info(witness.interface).name;
            self.error(
                "cannot-infer",
                self.ast.expr(expr).span,
                format_text(
                    self.budget,
                    format_args!(
                        "the type here can't be inferred, and `{callee}` needs it to \
                         choose a conformance to `{interface}`: annotate it"
                    ),
                )?,
            )?;
        }
        Ok(())
    }
}

pub(super) fn insert_flow(checker: &mut Checker<'_>, expr: ExprId, row: Row) -> CheckResult<()> {
    insert_final(
        checker.budget,
        &checker.table_storage.fn_flows,
        &mut checker.tables.finalized().fn_flows,
        expr,
        row,
        |old| {
            let work = retire::Retirement::retirement_work_in(old, checker.budget)?;
            checker.budget.work(work)
        },
    )
}

pub(super) fn retire_ty(budget: &dyn Budget, ty: &Ty) -> CheckResult<()> {
    let work = ty.retirement_work_in(budget)?;
    budget.work(work)
}

fn insert_final<K: Eq + Hash, V>(
    budget: &dyn Budget,
    storage: &MapStorage,
    values: &mut HashMap<K, V>,
    key: K,
    value: V,
    retire: impl FnOnce(&V) -> CheckResult<()>,
) -> CheckResult<()> {
    budget.lookup(0)?;
    let existing = values.get(&key);
    let new_entry = existing.is_none();
    if let Some(old) = existing {
        retire(old)?;
    } else {
        budget.nodes(1)?;
    }
    storage.reserve_insert(budget, values, new_entry)?;
    budget.lookup(0)?;
    values.insert(key, value);
    Ok(())
}

fn retire_tys(budget: &dyn Budget, types: &[Ty]) -> CheckResult<()> {
    for ty in types {
        budget.work(1)?;
        retire_ty(budget, ty)?;
    }
    Ok(())
}
