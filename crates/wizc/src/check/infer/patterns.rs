mod alternatives;
mod nominal;

use crate::check::transaction::retire;
use crate::compiler_control::materialize::{
    append_text, copy_text, format_text, reserve_set, reserve_vec, text_eq,
};
use crate::db::phase::scan::character;

use super::*;

type Shared = Option<std::rc::Rc<Vec<(String, u32)>>>;

struct PatternInput {
    pat: PatId,
    shared: Shared,
}

#[derive(Clone, Copy)]
enum Mode {
    Match,
    Binder { mutable: bool, parameter: bool },
}

impl Mode {
    fn flags(self) -> (bool, bool) {
        match self {
            Self::Match => (false, false),
            Self::Binder { mutable, parameter } => (mutable, parameter),
        }
    }
}

/// What a labeled pattern destructures: a struct or a labeled variant.
#[derive(Clone, Copy)]
enum FieldOwner {
    Struct(StructId),
    Variant(EnumId, u32),
}

struct StructPattern {
    pat: PatId,
    owner: FieldOwner,
    name: String,
    fields: Vec<(String, Ty)>,
    args: ast::PatArgs,
    shared: Shared,
    span: Span,
}

enum Step {
    Pattern {
        pat: PatId,
        expected: Ty,
        shared: Shared,
    },
    Alternative,
    Fields {
        input: StructPattern,
        next: usize,
        mapping: Vec<(u32, PatId)>,
        covered: HashSet<usize>,
        mapping_capacity: u64,
        covered_capacity: u64,
    },
}

struct Patterns<'checker, 'input> {
    checker: &'checker mut Checker<'input>,
    mode: Mode,
    pending: Vec<Step>,
    alternatives: Vec<alternatives::Frame>,
    pending_capacity: u64,
    alternatives_capacity: u64,
}

impl<'checker, 'input> Patterns<'checker, 'input> {
    fn new(checker: &'checker mut Checker<'input>, mode: Mode) -> Self {
        Self {
            checker,
            mode,
            pending: Vec::new(),
            alternatives: Vec::new(),
            pending_capacity: 0,
            alternatives_capacity: 0,
        }
    }

    fn bind(
        &mut self,
        pat: PatId,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
    ) -> CheckResult<()> {
        let shared = shared
            .map(|bindings| shared_bindings(self.checker.budget, bindings))
            .transpose()?
            .flatten();
        self.pattern(pat, self.checker.copy_ty(expected)?, shared)?;
        while self.step()? {}
        Ok(())
    }

    fn step(&mut self) -> CheckResult<bool> {
        self.checker.budget.work(1)?;
        let Some(step) = self.pending.pop() else {
            return Ok(false);
        };
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("check.infer");
        match step {
            Step::Pattern {
                pat,
                expected,
                shared,
            } => self.check(pat, expected, shared)?,
            Step::Alternative => self.finish_alternative()?,
            Step::Fields {
                input,
                next,
                mapping,
                covered,
                mapping_capacity,
                covered_capacity,
            } => self.struct_fields(
                input,
                next,
                mapping,
                covered,
                mapping_capacity,
                covered_capacity,
            )?,
        }
        Ok(true)
    }

    fn pattern(&mut self, pat: PatId, expected: Ty, shared: Shared) -> CheckResult<()> {
        self.push_step(Step::Pattern {
            pat,
            expected,
            shared,
        })?;
        Ok(())
    }

    fn push_step(&mut self, step: Step) -> CheckResult<()> {
        push(
            self.checker.budget,
            &mut self.pending,
            &mut self.pending_capacity,
            step,
        )
    }

    fn bind_binder(&mut self, pat: PatId, ty: &Ty, root: Option<u32>) -> CheckResult<()> {
        self.checker.budget.work(1)?;
        let direct_name = match &self.checker.ast.pat(pat).kind {
            ast::PatKind::Path {
                segments,
                args: None,
            } if segments.len() == 1
                && !character(self.checker.budget, &segments[0].text, 0)?
                    .is_some_and(char::is_uppercase) =>
            {
                Some((
                    copy_text(self.checker.budget, &segments[0].text)?,
                    segments[0].span,
                ))
            }
            _ => None,
        };
        if let (Some(root), Some((name, span))) = (root, direct_name) {
            self.checker.push_pat_ty(pat, self.checker.copy_ty(ty)?)?;
            self.checker.attach_param_name(root, &name, span)?;
            self.checker.insert_pat_res(pat, PatRes::Binding(root))?;
            return Ok(());
        }
        self.bind(pat, ty, None)?;
        Ok(())
    }
    fn refutable_binder(&mut self, span: Span) -> CheckResult<()> {
        if matches!(self.mode, Mode::Binder { .. }) {
            self.checker.error(
                "refutable-binder",
                span,
                "this pattern can fail to match: binders accept only names, `_`, tuples, and structs",
            )?;
        }
        Ok(())
    }

    /// Binds every name a pattern introduces, with nothing known about it.
    ///
    /// Used where the value's type is already marked: the pattern cannot be
    /// checked, but the names it writes are still in scope for the body, and
    /// a body full of `cannot find x` is a cascade rather than a diagnosis.
    fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) -> CheckResult<()> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        push(self.checker.budget, &mut pending, &mut capacity, pat)?;
        while !pending.is_empty() {
            self.checker.budget.work(1)?;
            let pat = pending.pop().expect("a pending pattern");
            let span = self.checker.ast.pat(pat).span;
            match materialize::copy_pat_kind(self.checker.budget, &self.checker.ast.pat(pat).kind)?
            {
                ast::PatKind::Tuple(elems) => {
                    for pat in elems.into_iter().rev() {
                        push(self.checker.budget, &mut pending, &mut capacity, pat)?;
                    }
                }
                ast::PatKind::Path { segments, args } => {
                    match args {
                        Some(args) => {
                            for arg in args.args.iter().rev() {
                                push(self.checker.budget, &mut pending, &mut capacity, arg.pat)?;
                            }
                        }
                        // A bare lowercase path is a binding; a qualified one names
                        // a variant, and binds nothing.
                        None if segments.len() == 1
                            && !character(self.checker.budget, &segments[0].text, 0)?
                                .is_some_and(|c| c.is_ascii_uppercase()) =>
                        {
                            let budget = self.checker.budget;
                            let error = materialize::error_type(budget)?;
                            let result =
                                self.bind_name(pat, &segments[0].text, &error, shared, span);
                            retire::finish(budget, error, result)?;
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn current_scope_bindings(&self) -> CheckResult<Vec<(String, resources::ScopeBinding)>> {
        self.checker.budget.work(1)?;
        match self.checker.body().scopes.last() {
            Some(scope) => materialize::sequence(self.checker.budget, scope, |(name, slot)| {
                self.checker.budget.nodes(1)?;
                Ok((copy_text(self.checker.budget, name)?, *slot))
            }),
            None => Ok(Vec::new()),
        }
    }

    fn bind_name(
        &mut self,
        pat: PatId,
        name: &str,
        ty: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) -> CheckResult<()> {
        let slot = match shared {
            Some(bindings) => match named(self.checker.budget, bindings, name)? {
                Some(index) => {
                    let slot = bindings[index].1;
                    let slot_ty = self
                        .checker
                        .copy_ty(&self.checker.body().locals[slot as usize].ty)?;
                    self.checker
                        .unify_at(ty, &slot_ty, span, "this or-pattern binding")?;
                    self.checker.insert_pat_res(pat, PatRes::Binding(slot))?;
                    Some(slot)
                }
                None => None,
            },
            None => {
                let (mutable, parameter) = self.mode.flags();
                let slot = self.checker.declare(
                    name,
                    mutable,
                    parameter,
                    self.checker.copy_ty(ty)?,
                    span,
                )?;
                self.checker.insert_pat_res(pat, PatRes::Binding(slot))?;
                Some(slot)
            }
        };
        if !self.record_name(name, span, slot)? && slot.is_none() {
            self.binding_mismatch(name, span)?;
        }
        Ok(())
    }

    fn check(&mut self, pat: PatId, expected: Ty, shared: Shared) -> CheckResult<()> {
        self.checker
            .push_pat_ty(pat, self.checker.copy_ty(&expected)?)?;
        let span = self.checker.ast.pat(pat).span;
        match materialize::copy_pat_kind(self.checker.budget, &self.checker.ast.pat(pat).kind)? {
            ast::PatKind::Missing(_) => {}
            ast::PatKind::Wildcard(refused) => {
                let slot = self
                    .checker
                    .reserve_hidden(self.checker.copy_ty(&expected)?)?;
                self.checker.insert_pat_res(pat, PatRes::Binding(slot))?;
                for arg in refused {
                    self.mark_pattern(arg, shared.as_deref().map(Vec::as_slice))?;
                }
            }
            ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => {
                let budget = self.checker.budget;
                let result = (|| {
                    self.refutable_binder(span)?;
                    let (found, what) = match &self.checker.ast.pat(pat).kind {
                        ast::PatKind::LitInt(value) => (
                            self.checker.int_literal(*value, Some(&expected), span)?,
                            "this pattern",
                        ),
                        ast::PatKind::LitBool(_) => {
                            (materialize::bool_type(budget)?, "this pattern")
                        }
                        ast::PatKind::LitStr(_) => (materialize::str_type(budget)?, "this pattern"),
                        ast::PatKind::Range { lo, hi, inclusive } => {
                            let (lo, hi, inclusive) = (*lo, *hi, *inclusive);
                            let found = self.checker.int_literal(lo, Some(&expected), span)?;
                            let _ = self.checker.int_literal(hi, Some(&expected), span)?;
                            // An out-of-range bound is the mistake, not the
                            // emptiness it may also cause.
                            let kind = found.int_kind().expect("an integer pattern type");
                            let empty = if inclusive { lo > hi } else { lo >= hi };
                            if empty && lo.fits(kind) && hi.fits(kind) {
                                self.checker.error(
                                    "empty-range-pattern",
                                    span,
                                    "this range matches nothing",
                                )?;
                            }
                            (found, "a range pattern")
                        }
                        _ => unreachable!("literal pattern"),
                    };
                    let result = self.checker.unify_at(&found, &expected, span, what);
                    retire::finish(budget, found, result)
                })();
                return retire::finish(budget, expected, result);
            }
            ast::PatKind::Tuple(elems) => {
                let budget = self.checker.budget;
                let result = (|| {
                    let shown = display_prepaid_in(
                        &self.checker.resolve(&expected)?,
                        self.checker.world,
                        budget,
                    )?;
                    shown.retire_in(budget, |shown| {
                        let types = match &mut self.checker.shallow(&expected)? {
                            Ty::Tuple(parts) if parts.len() != elems.len() => {
                                budget.work(1)?;
                                self.checker.error(
                                    "pattern-arity",
                                    span,
                                    format_text(
                                        budget,
                                        format_args!(
                                            "this pattern takes {} apart, but `{shown}` has {}",
                                            plural_in(budget, elems.len(), "piece")?,
                                            parts.len()
                                        ),
                                    )?,
                                )?;
                                for (pat, ty) in
                                    elems.into_iter().zip(std::mem::take(parts)).rev()
                                {
                                    self.pattern(pat, ty, shared.clone())?;
                                }
                                return Ok(());
                            }
                            Ty::Never => materialize::sequence(budget, &elems, |_| {
                                materialize::never_type(budget)
                            })?,
                            Ty::Var(_) | Ty::Error | Ty::Tuple(_) => {
                                let types = self.checker.fresh_many(elems.len())?;
                                let copied = materialize::copy_tys(budget, &types)?;
                                let found = materialize::tuple_type(budget, copied)?;
                                let result = self.checker.unify_at(
                                    &found,
                                    &expected,
                                    span,
                                    "this tuple pattern",
                                );
                                retire::finish(budget, found, result)?;
                                types
                            }
                            _ => {
                                self.checker.error(
                                    "pattern-type",
                                    span,
                                    format_text(
                                        budget,
                                        format_args!(
                                            "`{shown}` is not a tuple, so it cannot be taken apart here"
                                        ),
                                    )?,
                                )?;
                                materialize::sequence(budget, &elems, |_| {
                                    materialize::error_type(budget)
                                })?
                            }
                        };
                        for (pat, ty) in elems.into_iter().zip(types).rev() {
                            self.pattern(pat, ty, shared.clone())?;
                        }
                        Ok(())
                    })
                })();
                return retire::finish(budget, expected, result);
            }
            ast::PatKind::Or(alts) => {
                self.refutable_binder(span)?;
                self.start_alternatives(alts, expected, shared)?;
            }
            ast::PatKind::Path { segments, args } => {
                self.bind_path_pattern(
                    PatternInput { pat, shared },
                    &segments,
                    args.as_ref(),
                    &expected,
                    span,
                )?;
            }
        }
        Ok(())
    }
    fn struct_pattern(&mut self, input: StructPattern) -> CheckResult<()> {
        self.push_step(Step::Fields {
            input,
            next: 0,
            mapping: Vec::new(),
            covered: HashSet::new(),
            mapping_capacity: 0,
            covered_capacity: 0,
        })?;
        Ok(())
    }
    fn struct_fields(
        &mut self,
        input: StructPattern,
        mut next: usize,
        mut mapping: Vec<(u32, PatId)>,
        mut covered: HashSet<usize>,
        mut mapping_capacity: u64,
        mut covered_capacity: u64,
    ) -> CheckResult<()> {
        loop {
            self.checker.budget.work(1)?;
            let Some(arg) = input.args.args.get(next) else {
                break;
            };
            next += 1;
            let field_name = match &arg.label {
                Some(label) => copy_text(self.checker.budget, &label.text)?,
                None => match &self.checker.ast.pat(arg.pat).kind {
                    ast::PatKind::Path {
                        segments,
                        args: None,
                    } if segments.len() == 1 => copy_text(self.checker.budget, &segments[0].text)?,
                    _ => {
                        self.checker.error(
                            "struct-pattern-field",
                            self.checker.ast.pat(arg.pat).span,
                            "struct patterns take `field` or `field: pattern`",
                        )?;
                        continue;
                    }
                },
            };
            match named(self.checker.budget, &input.fields, &field_name)? {
                Some(index) => {
                    self.checker.budget.lookup(0)?;
                    if covered.contains(&index) {
                        self.checker.error(
                            "duplicate-field",
                            self.checker.ast.pat(arg.pat).span,
                            format_text(
                                self.checker.budget,
                                format_args!("field `{field_name}` matched twice"),
                            )?,
                        )?;
                        continue;
                    }
                    self.checker.budget.nodes(1)?;
                    let required = covered
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| self.checker.budget.overflow_error())?;
                    reserve_set(
                        self.checker.budget,
                        &mut covered,
                        &mut covered_capacity,
                        required,
                    )?;
                    covered.insert(index);
                    let pat = arg.pat;
                    let ty = self.checker.copy_ty(&input.fields[index].1)?;
                    let shared = input.shared.clone();
                    let index =
                        u32::try_from(index).map_err(|_| self.checker.budget.overflow_error())?;
                    push(
                        self.checker.budget,
                        &mut mapping,
                        &mut mapping_capacity,
                        (index, pat),
                    )?;
                    self.push_step(Step::Fields {
                        input,
                        next,
                        mapping,
                        covered,
                        mapping_capacity,
                        covered_capacity,
                    })?;
                    self.pattern(pat, ty, shared)?;
                    return Ok(());
                }
                None => self.checker.error(
                    "unknown-field",
                    self.checker.ast.pat(arg.pat).span,
                    format_text(
                        self.checker.budget,
                        format_args!("`{}` has no field `{field_name}`", input.name),
                    )?,
                )?,
            }
        }
        if !input.args.rest {
            let mut missing = String::new();
            let mut capacity = 0;
            let mut any = false;
            for (index, (name, _)) in input.fields.iter().enumerate() {
                self.checker.budget.work(1)?;
                self.checker.budget.lookup(0)?;
                if !covered.contains(&index) {
                    if any {
                        append_text(self.checker.budget, &mut missing, &mut capacity, ", ")?;
                    }
                    append_text(self.checker.budget, &mut missing, &mut capacity, name)?;
                    any = true;
                }
            }
            if any {
                self.checker.error(
                    "missing-fields",
                    input.span,
                    format_text(
                        self.checker.budget,
                        format_args!(
                            "pattern for `{}` is missing: {}, or add `..`",
                            input.name, missing
                        ),
                    )?,
                )?;
            }
        }
        let resolution = match input.owner {
            FieldOwner::Struct(id) => PatRes::Struct {
                id,
                fields: mapping,
            },
            FieldOwner::Variant(enm, variant) => PatRes::Variant {
                enm,
                variant,
                fields: mapping,
            },
        };
        self.checker.insert_pat_res(input.pat, resolution)?;
        Ok(())
    }
}

impl Checker<'_> {
    pub(super) fn bind_pattern(
        &mut self,
        pat: PatId,
        expected: &Ty,
        shared: Option<&[(String, u32)]>,
    ) -> CheckResult<()> {
        Patterns::new(self, Mode::Match).bind(pat, expected, shared)?;
        Ok(())
    }

    pub(super) fn bind_binder_pattern(
        &mut self,
        pat: PatId,
        ty: &Ty,
        mutable: bool,
        parameter: bool,
        root: Option<u32>,
    ) -> CheckResult<()> {
        Patterns::new(self, Mode::Binder { mutable, parameter }).bind_binder(pat, ty, root)?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn mark_pattern(
        &mut self,
        pat: PatId,
        shared: Option<&[(String, u32)]>,
    ) -> CheckResult<()> {
        Patterns::new(self, Mode::Match).mark_pattern(pat, shared)?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn current_scope_bindings(
        &mut self,
    ) -> CheckResult<Vec<(String, resources::ScopeBinding)>> {
        Patterns::new(self, Mode::Match).current_scope_bindings()
    }
}

fn shared_bindings(budget: &dyn Budget, bindings: &[(String, u32)]) -> CheckResult<Shared> {
    let copied = materialize::sequence(budget, bindings, |(name, slot)| {
        budget.nodes(1)?;
        Ok((copy_text(budget, name)?, *slot))
    })?;
    budget.nodes(1)?;
    Ok(Some(std::rc::Rc::new(copied)))
}

fn push<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> CheckResult<()> {
    budget.work(1)?;
    budget.nodes(1)?;
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| budget.overflow_error())?;
    reserve_vec(budget, values, capacity, required)?;
    values.push(value);
    Ok(())
}

fn named<T>(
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

#[cfg(test)]
mod tests;
