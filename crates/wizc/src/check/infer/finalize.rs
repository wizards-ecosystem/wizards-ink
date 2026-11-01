use std::collections::HashMap;
use std::hash::Hash;

use crate::ast::{self, ExprId, ExprKind};
use crate::check::traits::{Trait, TraitSet};
use crate::check::transaction::copy::BeforeImage;
use crate::check::transaction::{MapStorage, retire};
use crate::check::types::{BuiltinId, Row, Ty, with_display_in};
use crate::check::world::BoundWitness;
use crate::check::world::{BoundScope, Entailment, TypeDef, TypeLoweringScope, ValueDef};
use crate::check::{CallTarget, InoutMode, InoutSource, ModuleTables};
use crate::compiler_control::materialize::{
    Budget, copy_text, format_text, reserve_next, reserve_set, reserve_vec, text_eq,
};
use crate::compiler_control::{CompilerError, diagnostics as controlled_diagnostics};
use crate::span::Span;

use super::obligations::Phase;
use super::suggestions::{BorrowedCandidate, BorrowedCandidates, near_in};
use super::{CheckResult, Checker, OpaqueNominal, PendingInout, materialize, resources};

pub(super) const UNKNOWN_HERE: &str = "the type here isn't known yet: annotate it";
pub(super) const UNKNOWN_ITERABLE: &str = "what this loop iterates isn't known yet: annotate it";

#[derive(Clone, Copy)]
pub(super) enum UnresolvedCall<'text> {
    Function(&'text str),
    Method(&'text str),
}

#[derive(Clone, Copy)]
enum UfcsSuggestionSource<'value_def> {
    Local(&'value_def ValueDef),
    ReceiverHome(&'value_def ValueDef),
    PreludeFunction,
    PreludeValue(&'value_def ValueDef),
}

impl retire::FixedRetirement for UfcsSuggestionSource<'_> {
    const RETIREMENT_WORK: u64 = 2;
}

impl retire::Retirement for UfcsSuggestionSource<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> CheckResult<u64> {
        let work = <Self as retire::FixedRetirement>::RETIREMENT_WORK;
        budget.work(work)?;
        Ok(work)
    }
}

impl Checker<'_> {
    pub(super) fn suggest<'checker>(
        &'checker self,
        name: &str,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let candidates = self.nameable()?;
        candidates.with_sorted(self.budget, |candidates| {
            self.best_suggestion(candidates, name)
        })
    }

    pub(super) fn suggest_for<'checker>(
        &'checker self,
        name: &str,
        receiver: &Ty,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let known = self.known(receiver)?;
        let result = (|| {
            let home = match &known {
                Ty::Struct(id, _) => Some(self.world.struct_info(*id).module),
                Ty::Enum(id, _) => Some(self.world.enum_info(*id).module),
                _ => None,
            };
            let candidates = BorrowedCandidates::collect(self.budget, |candidates| {
                if let Some(home) = home
                    && let Some(lookups) = self.lookup_dependencies
                {
                    lookups.suggestions(self.budget, home)?;
                }
                for (candidate, definition) in &self.world.module(self.module_id).values {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        0,
                        UfcsSuggestionSource::Local(definition),
                    )?;
                }
                if let Some(home) = home
                    && home != self.module_id
                {
                    for (candidate, definition) in &self.world.module(home).values {
                        self.budget.work(1)?;
                        candidates.push_candidate(
                            self.budget,
                            candidate,
                            1,
                            UfcsSuggestionSource::ReceiverHome(definition),
                        )?;
                    }
                }
                for candidate in self.world.prelude_fns.keys() {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        2,
                        UfcsSuggestionSource::PreludeFunction,
                    )?;
                }
                for (candidate, definition) in &self.world.prelude_values {
                    self.budget.work(1)?;
                    candidates.push_candidate(
                        self.budget,
                        candidate,
                        3,
                        UfcsSuggestionSource::PreludeValue(definition),
                    )?;
                }
                Ok(())
            })?;
            candidates.with_sorted(self.budget, |candidates| {
                self.best_ufcs_suggestion(candidates, name, &known)
            })
        })();
        retire::finish(self.budget, known, result)
    }

    pub(super) fn enum_with_variant<'checker>(
        &'checker self,
        name: &str,
    ) -> CheckResult<Option<&'checker str>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.suggestions(self.budget, self.module_id)?;
        }
        let types = BorrowedCandidates::collect(self.budget, |types| {
            for (key, definition) in &self.world.module(self.module_id).types {
                self.budget.work(1)?;
                types.push_candidate(self.budget, key, 0, definition)?;
            }
            Ok(())
        })?;
        types.with_sorted(self.budget, |types| {
            for candidate in types {
                self.budget.work(1)?;
                if crate::check::world::is_anonymous(candidate.name) {
                    continue;
                }
                let TypeDef::Enum(id) = candidate.payload else {
                    continue;
                };
                let info = self.world.enum_info(*id);
                for (variant, _) in &info.variants {
                    self.budget.work(1)?;
                    if text_eq(self.budget, variant, name)? {
                        return Ok(Some(info.name.as_str()));
                    }
                }
            }
            Ok(None)
        })
    }

    pub(super) fn require(
        &mut self,
        ty: &Ty,
        wanted: Trait,
        span: Span,
        why: impl AsRef<str>,
    ) -> CheckResult<()> {
        let ty = self.copy_ty(ty)?;
        self.push_bound_obligation(ty, span, wanted, why.as_ref())
    }

    pub(super) fn instantiate(&mut self, bounds: &[TraitSet], what: &str) -> CheckResult<Vec<Ty>> {
        let args = self.fresh_many(bounds.len())?;
        let span = self.span_hint;
        self.require_bounds(&args, bounds, what, span)?;
        Ok(args)
    }

    pub(super) fn call_type_args(&self, expr: ExprId) -> CheckResult<Vec<ast::TypeId>> {
        self.budget.work(1)?;
        match &self.ast.expr(expr).kind {
            ExprKind::Call { type_args, .. } | ExprKind::MethodCall { type_args, .. } => {
                materialize::sequence(self.budget, type_args, |id| Ok(*id))
            }
            _ => Ok(Vec::new()),
        }
    }

    pub(super) fn instantiate_for_call(
        &mut self,
        expr: ExprId,
        bounds: &[TraitSet],
        what: &str,
        span: Span,
    ) -> CheckResult<Vec<Ty>> {
        let written = self.call_type_args(expr)?;
        if written.is_empty() {
            return self.instantiate(bounds, what);
        }
        let found = written.len();
        let mut args = Vec::new();
        let mut capacity = 0;
        for arg in written {
            self.budget.work(1)?;
            let ty = self.lower_type(arg)?;
            push(self.budget, &mut args, &mut capacity, ty)?;
        }
        if found != bounds.len() {
            self.budget.work(40)?;
            self.error(
                "type-arity",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{what}` takes {} type argument{}, found {found}",
                        bounds.len(),
                        if bounds.len() == 1 { "" } else { "s" }
                    ),
                )?,
            )?;
            for ty in args.iter().skip(bounds.len()) {
                retire_ty(self.budget, ty)?;
            }
            args.truncate(bounds.len());
            let remaining = bounds.len().saturating_sub(args.len());
            for ty in self.fresh_many(remaining)? {
                push(self.budget, &mut args, &mut capacity, ty)?;
            }
        }
        self.require_bounds(&args, bounds, what, span)?;
        Ok(args)
    }

    pub(super) fn builtin_bounds(&self, id: BuiltinId) -> CheckResult<Vec<TraitSet>> {
        self.world.builtin_param_bounds_in(id, self.budget)
    }

    pub(super) fn lower_type(&mut self, ty: ast::TypeId) -> CheckResult<Ty> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.type_tree(
                self.budget,
                self.module_id,
                self.ast,
                ty,
                &self.generic_names,
            )?;
        }
        let generics = self.generic_names.copy_in(self.budget)?;
        let world = self.world;
        let bounds = self.param_bounds.copy_in(self.budget)?;
        // A bare function type written in a body leaves its row to inference.
        let (lowered, diagnostics) = world.lower_type(
            self.budget,
            TypeLoweringScope {
                module_id: self.module_id,
                module: self.ast,
                generics: &generics,
                bounds: &bounds,
            },
            ty,
            &mut || self.fresh_row(),
        )?;
        self.extend_diagnostics(diagnostics)?;
        Ok(lowered)
    }

    pub(super) fn already_failed(&self, span: Span) -> CheckResult<bool> {
        for diagnostic in &self.tables.diagnostics {
            self.budget.work(1)?;
            if diagnostic.severity == crate::diagnostics::Severity::Error
                && ((span.start <= diagnostic.span.start && diagnostic.span.end <= span.end)
                    || (diagnostic.span.start <= span.start && span.end <= diagnostic.span.end))
            {
                return Ok(true);
            }
        }
        self.holds_a_mark(span)
    }

    pub(super) fn holds_a_mark(&self, span: Span) -> CheckResult<bool> {
        for expr in &self.ast.exprs {
            self.budget.work(1)?;
            if matches!(expr.kind, ExprKind::Missing(_))
                && span.start <= expr.span.start
                && expr.span.end <= span.end
            {
                return Ok(true);
            }
            if let ExprKind::Block(block) = &expr.kind {
                for statement in &block.statements {
                    self.budget.work(1)?;
                    if matches!(statement.kind, ast::StmtKind::RejectedFunction(_))
                        && span.start <= statement.span.start
                        && statement.span.end <= span.end
                    {
                        return Ok(true);
                    }
                }
            }
        }
        for pat in &self.ast.pats {
            self.budget.work(1)?;
            if matches!(pat.kind, ast::PatKind::Missing(_))
                && span.start <= pat.span.start
                && pat.span.end <= span.end
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a type is a variable a hole's type or a hole root holds.
    pub(super) fn hole_open(&self, ty: &Ty) -> CheckResult<bool> {
        let Ty::Var(var) = self.shallow(ty)? else {
            return Ok(false);
        };
        for root in self
            .holes_found
            .iter()
            .map(|(_, ty)| ty)
            .chain(self.hole_roots.iter())
        {
            self.budget.work(1)?;
            if self.unifier.occurs_in(var, root, self.budget)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// An overloaded call is unreached if its selecting operand has a hole's type, is `Never`, or diverges.
    pub(super) fn unreached_call(
        &mut self,
        selecting: ExprId,
        first: &Ty,
        call: UnresolvedCall<'_>,
        span: Span,
    ) -> CheckResult<Option<Ty>> {
        if self.hole_open(first)? {
            let message = self.unresolved_call(call)?;
            return self.unreached(first, span, &message).map(Some);
        }
        if matches!(self.shallow(first)?, Ty::Never)
            || crate::check::diverges(&self.tables, self.ast, selecting)
        {
            return materialize::never_type(self.budget).map(Some);
        }
        Ok(None)
    }

    pub(super) fn unresolved_call(&self, call: UnresolvedCall<'_>) -> CheckResult<String> {
        let (subject, name) = match call {
            UnresolvedCall::Function(name) => ("the type here", name),
            UnresolvedCall::Method(name) => ("the receiver's type", name),
        };
        format_text(
            self.budget,
            format_args!("{subject} isn't known yet, so `{name}` can't be resolved: annotate it"),
        )
    }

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
        self.publish_holes()?;
        let obligations = std::mem::take(&mut self.obligations);
        for phase in Phase::FINALIZATION {
            self.budget.work(1)?;
            let diagnostics = obligations.diagnostics(self.obligation_context(), 0, phase)?;
            self.extend_diagnostics(diagnostics)?;
        }
        self.settle_hole_owed()?;

        self.report_uninferred()?;
        self.publish_call_type_args()?;
        for pending in std::mem::take(&mut self.inout_types) {
            self.publish_inout_source(pending)?;
        }
        self.publish_expr_types()?;
        self.publish_binding_types()?;
        self.publish_pat_types()?;
        let retirement = self.unifier.retirement_work_in(self.budget)?;
        self.budget.work(retirement)?;
        self.budget.poll()?;
        Ok(self.tables.into_inner())
    }

    fn nameable(&self) -> CheckResult<BorrowedCandidates<'_, bool>> {
        BorrowedCandidates::collect(self.budget, |candidates| {
            for body in self.bodies.iter() {
                self.budget.work(1)?;
                for scope in &body.scopes {
                    self.budget.work(1)?;
                    for (name, _) in scope {
                        self.budget.work(1)?;
                        candidates.push_candidate(self.budget, name, 0, true)?;
                    }
                }
            }
            for name in self.world.module(self.module_id).values.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(
                    self.budget,
                    name,
                    1,
                    !crate::check::world::is_anonymous(name),
                )?;
            }
            for name in self.world.module(self.module_id).variants.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 2, true)?;
            }
            for name in self.world.prelude_values.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 3, true)?;
            }
            for name in self.world.prelude_fns.keys() {
                self.budget.work(1)?;
                candidates.push_candidate(self.budget, name, 4, true)?;
            }
            Ok(())
        })
    }

    fn best_suggestion<'candidates>(
        &self,
        candidates: &[BorrowedCandidate<'candidates, bool>],
        name: &str,
    ) -> CheckResult<Option<&'candidates str>> {
        let mut best: Option<(usize, u8, &'candidates str)> = None;
        let mut index = 0;
        while index < candidates.len() {
            let candidate = candidates[index].name;
            let mut nearest: Option<u8> = None;
            let mut next = index;
            while next < candidates.len() && text_eq(self.budget, candidate, candidates[next].name)?
            {
                self.budget.work(1)?;
                if candidates[next].payload && nearest.is_none() {
                    nearest = Some(candidates[next].rank);
                }
                next += 1;
            }
            self.budget.work(1)?;
            let Some(rank) = nearest else {
                index = next;
                continue;
            };
            let Some(distance) = near_in(self.budget, candidate, name)? else {
                index = next;
                continue;
            };
            // At equal distance the nearer scope's name is the likelier intent.
            if best.is_none_or(|(old, old_rank, _)| (distance, rank) < (old, old_rank)) {
                best = Some((distance, rank, candidate));
            }
            index = next;
        }
        Ok(best.map(|(_, _, name)| name))
    }

    fn best_ufcs_suggestion<'candidates>(
        &self,
        candidates: &[BorrowedCandidate<'candidates, UfcsSuggestionSource<'candidates>>],
        name: &str,
        receiver: &Ty,
    ) -> CheckResult<Option<&'candidates str>> {
        let mut best: Option<(usize, &'candidates str)> = None;
        let mut index = 0;
        while index < candidates.len() {
            let candidate = candidates[index].name;
            let mut eligible = false;
            let mut next = index;
            while next < candidates.len() && text_eq(self.budget, candidate, candidates[next].name)?
            {
                self.budget.work(1)?;
                eligible |= match candidates[next].payload {
                    UfcsSuggestionSource::Local(definition) => !definition.fns().is_empty(),
                    UfcsSuggestionSource::ReceiverHome(definition) => {
                        let mut visible = false;
                        for function in definition.fns() {
                            self.budget.work(1)?;
                            visible |= self.world.fn_info(*function).public;
                        }
                        visible
                    }
                    UfcsSuggestionSource::PreludeFunction => true,
                    UfcsSuggestionSource::PreludeValue(definition) => {
                        matches!(definition, ValueDef::Builtins(set) if !set.is_empty())
                    }
                };
                next += 1;
            }
            self.budget.work(1)?;
            if eligible && let Some(distance) = near_in(self.budget, candidate, name)? {
                let found = self.world.ufcs_candidates_in(
                    self.module_id,
                    candidate,
                    receiver,
                    &self.param_bounds,
                    self.budget,
                )?;
                let fits = !found.is_empty();
                found.retire_in(self.budget)?;
                if fits && best.is_none_or(|(old, _)| distance < old) {
                    best = Some((distance, candidate));
                }
            }
            index = next;
        }
        Ok(best.map(|(_, name)| name))
    }

    fn require_bounds(
        &mut self,
        args: &[Ty],
        bounds: &[TraitSet],
        what: &str,
        span: Span,
    ) -> CheckResult<()> {
        for (arg, wanted) in args.iter().zip(bounds) {
            self.budget.work(1)?;
            for &wanted in wanted {
                self.budget.work(1)?;
                self.require(
                    arg,
                    wanted,
                    span,
                    format_text(self.budget, format_args!("`{what}` needs it"))?,
                )?;
            }
        }
        Ok(())
    }

    fn publish_holes(&mut self) -> CheckResult<()> {
        for index in 0..self.holes_found.len() {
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
                    format_args!("`wzi serve` and `wzi mcp` answer `fits` with what would go here"),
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

    fn settle_hole_owed(&mut self) -> CheckResult<()> {
        let mut open = Vec::new();
        let mut capacity = 0;
        if !self.holes_found.is_empty() || !self.hole_roots.is_empty() {
            for index in 0..self.expr_tys.len() {
                self.budget.work(1)?;
                if matches!(self.shallow(&self.expr_tys[index].1)?, Ty::Var(_)) {
                    push(self.budget, &mut open, &mut capacity, index)?;
                }
            }
            for index in 0..self.holes_found.len() + self.hole_roots.len() {
                self.budget.work(1)?;
                let ty = match index.checked_sub(self.holes_found.len()) {
                    None => self.copy_ty(&self.holes_found[index].1)?,
                    Some(root) => self.copy_ty(&self.hole_roots[root])?,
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
    while !pending.is_empty() {
        budget.work(1)?;
        let ty = pending.pop().expect("a pending type");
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

fn retire_ty(budget: &dyn Budget, ty: &Ty) -> CheckResult<()> {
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
