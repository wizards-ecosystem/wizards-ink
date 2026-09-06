use super::*;
use crate::check::transaction::{MapStorage, copy::BeforeImage};
use crate::check::types::display_in;
use crate::compiler_control::diagnostics as controlled_diagnostics;
use crate::compiler_control::materialize::{
    Budget, copy_text, format_text, reserve_set, reserve_vec, text_eq,
};
use crate::db::phase::scan::character;
use std::cmp::Ordering;
use std::hash::Hash;

impl Checker<'_> {
    pub(super) fn suggest(&self, name: &str) -> CheckResult<Option<String>> {
        self.suggest_among(name, |_| Ok(true))
    }

    pub(super) fn suggest_for(&mut self, name: &str, receiver: &Ty) -> CheckResult<Option<String>> {
        let mut best: Option<(usize, String)> = None;
        self.budget.poll()?;
        for candidate in self.world.ufcs_names(self.module_id, receiver) {
            self.budget.work(1)?;
            let Some(distance) = near_in(self.budget, &candidate, name)? else {
                continue;
            };
            let known = self.known(receiver)?;
            let fits = !self
                .world
                .ufcs_candidates_in(
                    self.module_id,
                    &candidate,
                    &known,
                    &self.param_bounds,
                    self.budget,
                )?
                .is_empty();
            if !fits {
                continue;
            }
            let replace = match &best {
                None => true,
                Some((old, text)) => {
                    distance < *old
                        || distance == *old
                            && compare_text(self.budget, &candidate, text)? == Ordering::Less
                }
            };
            if replace {
                best = Some((distance, candidate));
            }
        }
        Ok(best.map(|(_, name)| name))
    }

    pub(super) fn nameable(&self) -> CheckResult<Vec<String>> {
        fn add(
            budget: &dyn Budget,
            values: &mut Vec<String>,
            capacity: &mut u64,
            name: &str,
        ) -> CheckResult<()> {
            budget.nodes(1)?;
            let name = copy_text(budget, name)?;
            push(budget, values, capacity, name)
        }
        let mut out = Vec::new();
        let mut capacity = 0;
        for body in self.bodies.iter() {
            self.budget.work(1)?;
            for scope in &body.scopes {
                self.budget.work(1)?;
                for (name, _) in scope.iter() {
                    add(self.budget, &mut out, &mut capacity, name)?;
                }
            }
        }
        for name in self.world.module(self.module_id).values.keys() {
            self.budget.work(1)?;
            if !crate::check::world::is_anonymous(name) {
                add(self.budget, &mut out, &mut capacity, name)?;
            }
        }
        for name in self.world.module(self.module_id).variants.keys() {
            add(self.budget, &mut out, &mut capacity, name)?;
        }
        for name in self.world.prelude_values.keys() {
            add(self.budget, &mut out, &mut capacity, name)?;
        }
        for name in self.world.prelude_fns.keys() {
            add(self.budget, &mut out, &mut capacity, name)?;
        }
        let mut bytes = 0u64;
        for name in &out {
            self.budget.work(1)?;
            bytes = bytes
                .checked_add(name.len() as u64)
                .ok_or_else(|| self.budget.overflow_error())?;
        }
        self.budget.sort(out.len() as u64, bytes)?;
        out.sort_unstable();
        let mut written = 0;
        for read in 0..out.len() {
            self.budget.work(1)?;
            if written == 0 || !text_eq(self.budget, &out[written - 1], &out[read])? {
                out.swap(written, read);
                written += 1;
            }
        }
        out.truncate(written);
        Ok(out)
    }

    pub(super) fn variant_named(&self, name: &str) -> CheckResult<Option<String>> {
        let mut types = Vec::new();
        let mut capacity = 0;
        let mut bytes = 0u64;
        for (key, def) in &self.world.module(self.module_id).types {
            self.budget.work(1)?;
            if !crate::check::world::is_anonymous(key) {
                bytes = bytes
                    .checked_add(key.len() as u64)
                    .ok_or_else(|| self.budget.overflow_error())?;
                push(self.budget, &mut types, &mut capacity, (key, def))?;
            }
        }
        self.budget.sort(types.len() as u64, bytes)?;
        types.sort_by_key(|(key, _)| *key);
        for (_, def) in types {
            self.budget.work(1)?;
            let TypeDef::Enum(id) = def else { continue };
            let info = self.world.enum_info(*id);
            for (variant, _) in &info.variants {
                self.budget.work(1)?;
                if text_eq(self.budget, variant, name)? {
                    return Ok(Some(format_text(
                        self.budget,
                        format_args!("{}.{name}", info.name),
                    )?));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn suggest_among(
        &self,
        name: &str,
        keep: impl Fn(&str) -> CheckResult<bool>,
    ) -> CheckResult<Option<String>> {
        let mut best: Option<(usize, String)> = None;
        for candidate in self.nameable()? {
            self.budget.work(1)?;
            if !keep(&candidate)? {
                continue;
            }
            let Some(distance) = near_in(self.budget, &candidate, name)? else {
                continue;
            };
            let replace = match &best {
                None => true,
                Some((old, text)) => {
                    distance < *old
                        || distance == *old
                            && compare_text(self.budget, &candidate, text)? == Ordering::Less
                }
            };
            if replace {
                best = Some((distance, candidate));
            }
        }
        Ok(best.map(|(_, name)| name))
    }

    // ---- expressions ----

    pub(super) fn require(
        &mut self,
        ty: &Ty,
        wanted: Trait,
        span: Span,
        why: impl AsRef<str>,
    ) -> CheckResult<()> {
        let ty = self.copy_ty(ty)?;
        let why = copy_text(self.budget, why.as_ref())?;
        self.budget.nodes(1)?;
        self.push_obligation(ty, span, Requirement::Bound { wanted, why })
    }

    pub(super) fn instantiate(&mut self, bounds: &[TraitSet], what: &str) -> CheckResult<Vec<Ty>> {
        let args = self.fresh_many(bounds.len())?;
        let span = self.span_hint;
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
        Ok(args)
    }

    pub(super) fn builtin_bounds(&self, id: BuiltinId) -> CheckResult<Vec<TraitSet>> {
        self.world.builtin_param_bounds_in(id, self.budget)
    }

    pub(super) fn lower_type(&mut self, ty: ast::TypeId) -> CheckResult<Ty> {
        let mut diags = Vec::new();
        let generics = self.generic_names.copy_in(self.budget)?;
        self.budget.poll()?;
        let lowered = self.world.lower_type(
            self.module_id,
            self.ast,
            &generics,
            &self.param_bounds,
            ty,
            &mut diags,
        );
        self.extend_diagnostics(diags)?;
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
            if matches!(expr.kind, ExprKind::Missing)
                && span.start <= expr.span.start
                && expr.span.end <= span.end
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn hole_inside(&self, span: Span) -> CheckResult<bool> {
        for (expr, _) in self.holes_found.iter() {
            self.budget.work(1)?;
            let hole = self.ast.expr(*expr).span;
            if span.start <= hole.start && hole.end <= span.end {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn finish(mut self) -> CheckResult<ModuleTables> {
        self.assert_settled();
        self.probes.assert_finished();
        for index in 0..self.holes_found.len() {
            self.budget.work(1)?;
            let expr = self.holes_found[index].0;
            let ty = self.copy_ty(&self.holes_found[index].1)?;
            let span = self.ast.expr(expr).span;
            let shown = self.known(&ty)?;
            let resolved = self.resolve(&ty)?;
            let message = if matches!(shown, Ty::Var(_) | Ty::Error) {
                copy_text(
                    self.budget,
                    "nothing here says what `???` should be — annotate it, or fill in enough around it that the compiler can tell",
                )?
            } else {
                format_text(
                    self.budget,
                    format_args!(
                        "`???` here is {}",
                        display_in(&shown, self.world, self.budget)?
                    ),
                )?
            };
            let mut diagnostic = controlled_diagnostics::new(
                self.budget,
                crate::diagnostics::Severity::Warning,
                "hole",
                span,
                format_args!("{message}"),
            )?;
            self.budget.work(1)?;
            self.budget.nodes(1)?;
            let fixit = crate::diagnostics::FixIt {
                message: copy_text(
                    self.budget,
                    "`wzi serve` and `wzi mcp` answer `fits` with what would go here",
                )?,
                edits: Vec::new(),
                applicability: crate::diagnostics::Applicability::MaybeIncorrect,
            };
            reserve_vec(self.budget, &mut diagnostic.fixits, &mut 0, 1)?;
            diagnostic.fixits.push(fixit);
            self.push_diagnostic(diagnostic)?;
            resources::capacity(&self.table_storage.holes, |capacity| {
                self.tables.push_in(
                    |tables| &mut tables.holes,
                    crate::check::Hole {
                        expr,
                        span,
                        ty: resolved,
                    },
                    self.budget,
                    &mut self.resources.tables,
                    capacity,
                )
            })?;
            self.mark(&ty)?;
            retire_ty(self.budget, &shown)?;
            retire_ty(self.budget, &ty)?;
        }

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
                        "the type here can't be inferred — add an annotation",
                    )?;
                }
            }
            retire_ty(self.budget, &ty)?;
        }
        let obligations = std::mem::take(&mut self.obligations);
        for phase in Phase::FINALIZATION {
            self.budget.work(1)?;
            let diagnostics = obligations.diagnostics(self.obligation_context(), 0, phase)?;
            self.extend_diagnostics(diagnostics)?;
        }
        for (expr, args) in std::mem::take(&mut self.call_type_args) {
            self.budget.work(1)?;
            let resolved = materialize::sequence(self.budget, &args, |ty| self.resolve(ty))?;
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
        for index in self.bindings_start..self.tables.bindings.len() {
            self.budget.work(1)?;
            let ty = self.resolve(&self.tables.bindings[index].ty)?;
            retire_ty(self.budget, &self.tables.bindings[index].ty)?;
            self.tables.finalized().bindings[index].ty = ty;
        }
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
        self.budget.poll()?;
        Ok(self.tables.into_inner())
    }
}

fn retire_ty(budget: &dyn Budget, ty: &Ty) -> CheckResult<()> {
    let work = ty.retirement_work_in(budget)?;
    budget.work(work)
}

fn retire_tys(budget: &dyn Budget, types: &[Ty]) -> CheckResult<()> {
    for ty in types {
        budget.work(1)?;
        retire_ty(budget, ty)?;
    }
    Ok(())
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

fn push<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> CheckResult<()> {
    budget.work(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn compare_text(budget: &dyn Budget, left: &str, right: &str) -> CheckResult<Ordering> {
    budget.work(1)?;
    for index in 0..left.len().min(right.len()) {
        budget.work(2)?;
        let order = left.as_bytes()[index].cmp(&right.as_bytes()[index]);
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
    Ok(left.len().cmp(&right.len()))
}

pub(super) fn near_in(
    budget: &dyn Budget,
    candidate: &str,
    written: &str,
) -> CheckResult<Option<usize>> {
    if text_eq(budget, candidate, written)? || written.len() <= 2 {
        return Ok(None);
    }
    budget.poll()?;
    let folded_candidate = candidate.to_lowercase();
    let folded_written = written.to_lowercase();
    budget.poll()?;
    let folded = edit_distance_in(budget, &folded_candidate, &folded_written)?
        .checked_mul(2)
        .ok_or_else(|| budget.overflow_error())?;
    let exact = edit_distance_in(budget, candidate, written)?
        .checked_mul(2)
        .ok_or_else(|| budget.overflow_error())?;
    let distance = folded
        .min(exact)
        .checked_add(usize::from(folded < exact))
        .ok_or_else(|| budget.overflow_error())?;
    Ok((distance <= 4).then_some(distance))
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
                " — Wizzy has no null: an absent value is `None`, and a type that may be absent is `Option<T>`",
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
            Ty::Struct(id, _) if matches!(wanted, OpaqueNominal::Struct(want) if *id == want) => {
                return Ok(true);
            }
            Ty::Enum(id, _) if matches!(wanted, OpaqueNominal::Enum(want) if *id == want) => {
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
            | ExprKind::Range { .. }
            | ExprKind::Tuple(_)
            | ExprKind::List(_)
            | ExprKind::MapLit(_)
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::Missing
    )
}

pub(super) fn edit_distance_in(budget: &dyn Budget, a: &str, b: &str) -> CheckResult<usize> {
    fn chars(budget: &dyn Budget, text: &str) -> CheckResult<Vec<char>> {
        let mut values = Vec::new();
        let mut capacity = 0;
        let mut offset = 0;
        while let Some(value) = character(budget, text, offset)? {
            push(budget, &mut values, &mut capacity, value)?;
            offset += value.len_utf8();
        }
        Ok(values)
    }
    let a = chars(budget, a)?;
    let b = chars(budget, b)?;
    let columns = b
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    let mut prev = Vec::new();
    let mut cur = Vec::new();
    reserve_vec(budget, &mut prev, &mut 0, columns)?;
    reserve_vec(budget, &mut cur, &mut 0, columns)?;
    for index in 0..columns {
        budget.work(2)?;
        prev.push(index);
        cur.push(0usize);
    }
    for i in 1..=a.len() {
        budget.work(1)?;
        cur[0] = i;
        for j in 1..=b.len() {
            budget.work(1)?;
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = prev[j]
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?
                .min(
                    cur[j - 1]
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?,
                )
                .min(
                    prev[j - 1]
                        .checked_add(cost)
                        .ok_or_else(|| budget.overflow_error())?,
                );
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    budget.work(1)?;
    Ok(prev[b.len()])
}

pub(super) fn plural_in(budget: &dyn Budget, n: usize, noun: &str) -> CheckResult<String> {
    budget.work(1)?;
    format_text(
        budget,
        format_args!("{n} {noun}{}", if n == 1 { "" } else { "s" }),
    )
}

pub(super) fn ordinal_in(budget: &dyn Budget, n: usize) -> CheckResult<String> {
    budget.work(2)?;
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format_text(budget, format_args!("{n}{suffix}"))
}
