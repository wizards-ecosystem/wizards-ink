mod alternatives;
mod nominal;

use std::collections::HashSet;
use std::rc::Rc;

use crate::ast;
use crate::check::PatRes;
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{append_text, copy_text, format_text, reserve_set};
use crate::db::phase::scan::character;
use wizir::ids::PatId;
use wizir::ids::{EnumId, StructId};
use wizir::span::Span;

use super::primitives::{named, plural_in, push_node};
use super::{CheckResult, Checker, materialize};

type SharedBindings = Option<Rc<Vec<(String, u32)>>>;

struct PatternInput {
    pat: PatId,
    shared: SharedBindings,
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
    shared: SharedBindings,
    span: Span,
    field_rejected: bool,
}

enum Step {
    Pattern {
        pat: PatId,
        expected: Ty,
        shared: SharedBindings,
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
    refutable_reported: bool,
    scope_start: usize,
    pending: Vec<Step>,
    alternatives: Vec<alternatives::Frame>,
    pending_capacity: u64,
    alternatives_capacity: u64,
}

impl<'checker, 'input> Patterns<'checker, 'input> {
    fn new(checker: &'checker mut Checker<'input>, mode: Mode) -> Self {
        let scope_start = checker.body().scopes.last().expect("scope").len();
        Self {
            checker,
            mode,
            refutable_reported: false,
            scope_start,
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
            .transpose()?;
        self.pattern(pat, self.checker.copy_ty(expected)?, shared)?;
        while self.step()? {}
        Ok(())
    }

    fn step(&mut self) -> CheckResult<bool> {
        self.checker.budget.work(1)?;
        let Some(step) = self.pending.pop() else {
            return Ok(false);
        };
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

    fn pattern(&mut self, pat: PatId, expected: Ty, shared: SharedBindings) -> CheckResult<()> {
        self.push_step(Step::Pattern {
            pat,
            expected,
            shared,
        })?;
        Ok(())
    }

    fn push_step(&mut self, step: Step) -> CheckResult<()> {
        push_node(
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
                    .is_some_and(|first| first.is_ascii_uppercase()) =>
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
            let generated = self.checker.ast.is_generated_pat(pat);
            self.checker
                .attach_param_name(root, &name, span, generated)?;
            self.checker
                .insert_pattern_resolution(pat, PatRes::Binding(root))?;
            return Ok(());
        }
        self.bind(pat, ty, None)?;
        Ok(())
    }
    fn refutable_binder(&mut self, span: Span) -> CheckResult<()> {
        if matches!(self.mode, Mode::Binder { .. }) && !self.refutable_reported {
            self.refutable_reported = true;
            self.checker.error(
                "refutable-binder",
                span,
                "this pattern can fail to match: binders accept only names, `_`, tuples, and structs",
            )?;
        }
        Ok(())
    }

    fn mark_input(&mut self, input: &PatternInput) -> CheckResult<()> {
        self.mark_pattern(input.pat, input.shared.as_deref().map(Vec::as_slice))
    }

    /// Every name a pattern introduces, bound with nothing known about it, for a value whose type is already marked.
    fn mark_pattern(&mut self, pat: PatId, shared: Option<&[(String, u32)]>) -> CheckResult<()> {
        self.mark_names(pat, shared, false)
    }

    /// With `repeated`, a name this pattern already bound is written again by the same mistake, not a second one.
    fn mark_names(
        &mut self,
        pat: PatId,
        shared: Option<&[(String, u32)]>,
        repeated: bool,
    ) -> CheckResult<()> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        push_node(
            self.checker.budget,
            &mut pending,
            &mut capacity,
            (pat, repeated),
        )?;
        while let Some((pat, repeated)) = pending.pop() {
            self.checker.budget.work(1)?;
            let span = self.checker.ast.pat(pat).span;
            match materialize::copy_pat_kind(self.checker.budget, &self.checker.ast.pat(pat).kind)?
            {
                ast::PatKind::Tuple(parts) | ast::PatKind::Wildcard(parts) => {
                    for pat in parts.into_iter().rev() {
                        push_node(
                            self.checker.budget,
                            &mut pending,
                            &mut capacity,
                            (pat, repeated),
                        )?;
                    }
                }
                ast::PatKind::Or(alternatives) => {
                    for pat in alternatives.into_iter().rev() {
                        push_node(
                            self.checker.budget,
                            &mut pending,
                            &mut capacity,
                            (pat, true),
                        )?;
                    }
                }
                ast::PatKind::Path {
                    args: Some(args), ..
                } => {
                    for arg in args.args.iter().rev() {
                        push_node(
                            self.checker.budget,
                            &mut pending,
                            &mut capacity,
                            (arg.pat, repeated),
                        )?;
                    }
                }
                // A bare lowercase path is a binding; a qualified one names a variant.
                ast::PatKind::Path {
                    segments,
                    args: None,
                } if segments.len() == 1
                    && !character(self.checker.budget, &segments[0].text, 0)?
                        .is_some_and(|first| first.is_ascii_uppercase()) =>
                {
                    if repeated
                        && shared.is_none()
                        && self
                            .checker
                            .binding_exists_from(self.scope_start, &segments[0].text)?
                    {
                        continue;
                    }
                    let budget = self.checker.budget;
                    let error = materialize::error_type(budget)?;
                    let result = self.bind_name(pat, &segments[0].text, &error, shared, span);
                    retire::finish(budget, error, result)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn bind_name(
        &mut self,
        pat: PatId,
        name: &str,
        ty: &Ty,
        shared: Option<&[(String, u32)]>,
        span: Span,
    ) -> CheckResult<()> {
        let slot = if let Some(bindings) = shared {
            if let Some(index) = named(self.checker.budget, bindings, name)? {
                let slot = bindings[index].1;
                let slot_ty = self
                    .checker
                    .copy_ty(&self.checker.body().locals[slot as usize].ty)?;
                self.checker
                    .unify_at(ty, &slot_ty, span, "this or-pattern binding")?;
                self.checker
                    .insert_pattern_resolution(pat, PatRes::Binding(slot))?;
                Some(slot)
            } else {
                None
            }
        } else {
            let (mutable, parameter) = self.mode.flags();
            let ty = self.checker.copy_ty(ty)?;
            let slot = self
                .checker
                .declare(name, mutable, parameter, ty, span, pat)?;
            self.checker
                .insert_pattern_resolution(pat, PatRes::Binding(slot))?;
            Some(slot)
        };
        let (alternative, duplicate) = self.record_name(name, span, slot)?;
        if duplicate && shared.is_some() {
            self.checker.report_duplicate_binding(name, span)?;
        }
        if !alternative && slot.is_none() {
            self.binding_mismatch(name, span)?;
        }
        Ok(())
    }

    fn check(&mut self, pat: PatId, expected: Ty, shared: SharedBindings) -> CheckResult<()> {
        self.checker
            .push_pat_ty(pat, self.checker.copy_ty(&expected)?)?;
        let span = self.checker.ast.pat(pat).span;
        match materialize::copy_pat_kind(self.checker.budget, &self.checker.ast.pat(pat).kind)? {
            ast::PatKind::Missing(_) => {}
            ast::PatKind::Wildcard(refused) => {
                let slot = self
                    .checker
                    .reserve_hidden(self.checker.copy_ty(&expected)?)?;
                self.checker
                    .insert_pattern_resolution(pat, PatRes::Binding(slot))?;
                for arg in refused {
                    self.mark_pattern(arg, shared.as_deref().map(Vec::as_slice))?;
                }
            }
            ast::PatKind::LitInt(_)
            | ast::PatKind::LitBool(_)
            | ast::PatKind::LitStr(_)
            | ast::PatKind::Range { .. } => {
                return self.check_literal(pat, expected, span);
            }
            ast::PatKind::Tuple(items) => {
                return self.check_tuple(pat, items, expected, &shared, span);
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

    fn check_literal(&mut self, pat: PatId, expected: Ty, span: Span) -> CheckResult<()> {
        let budget = self.checker.budget;
        let result = (|| {
            self.refutable_binder(span)?;
            let (found, what) = match &self.checker.ast.pat(pat).kind {
                ast::PatKind::LitInt(value) => (
                    self.checker.int_literal(*value, Some(&expected), span)?,
                    "this pattern",
                ),
                ast::PatKind::LitBool(_) => (materialize::bool_type(budget)?, "this pattern"),
                ast::PatKind::LitStr(_) => (materialize::str_type(budget)?, "this pattern"),
                ast::PatKind::Range { lo, hi, inclusive } => {
                    let (lo, hi, inclusive) = (*lo, *hi, *inclusive);
                    let found = self.checker.int_literal(lo, Some(&expected), span)?;
                    let _ = self.checker.int_literal(hi, Some(&expected), span)?;
                    // An out-of-range bound is reported in place of the emptiness it may cause.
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
        retire::finish(budget, expected, result)
    }

    fn check_tuple(
        &mut self,
        pat: PatId,
        items: Vec<PatId>,
        expected: Ty,
        shared: &SharedBindings,
        span: Span,
    ) -> CheckResult<()> {
        let budget = self.checker.budget;
        let result = (|| {
            let shown = self.checker.show(&expected)?;
            shown.retire_in(budget, |shown| {
                let types = self.tuple_element_types(pat, &items, &expected, span, shown)?;
                for pat in items.iter().skip(types.len()) {
                    self.mark_pattern(*pat, shared.as_deref().map(Vec::as_slice))?;
                }
                for (pat, ty) in items.into_iter().zip(types).rev() {
                    self.pattern(pat, ty, shared.clone())?;
                }
                Ok(())
            })
        })();
        retire::finish(budget, expected, result)
    }

    fn mark_rejected_tuple(&mut self, pat: PatId) -> CheckResult<()> {
        let slot = self
            .checker
            .reserve_hidden(materialize::error_type(self.checker.budget)?)?;
        self.checker
            .insert_pattern_resolution(pat, PatRes::Binding(slot))
    }

    fn tuple_element_types(
        &mut self,
        pat: PatId,
        items: &[PatId],
        expected: &Ty,
        span: Span,
        shown: &str,
    ) -> CheckResult<Vec<Ty>> {
        let budget = self.checker.budget;
        Ok(match &mut self.checker.shallow(expected)? {
            Ty::Tuple(parts) if parts.len() != items.len() => {
                budget.work(1)?;
                self.checker.error(
                    "pattern-arity",
                    span,
                    format_text(
                        budget,
                        format_args!(
                            "this pattern takes {} apart, but `{shown}` has {}",
                            plural_in(budget, items.len(), "piece")?,
                            parts.len()
                        ),
                    )?,
                )?;
                self.mark_rejected_tuple(pat)?;
                std::mem::take(parts)
            }
            Ty::Never => materialize::sequence(budget, items, |_| materialize::never_type(budget))?,
            Ty::Tuple(parts) => std::mem::take(parts),
            Ty::Error => materialize::sequence(budget, items, |_| materialize::error_type(budget))?,
            Ty::Var(_) => {
                let types = self.checker.fresh_many(items.len())?;
                let copied = materialize::copy_tys(budget, &types)?;
                let found = materialize::tuple_type(budget, copied)?;
                let result = self
                    .checker
                    .unify_at(&found, expected, span, "this tuple pattern");
                retire::finish(budget, found, result)?;
                types
            }
            _ => {
                self.checker.error(
                    "pattern-type",
                    span,
                    format_text(
                        budget,
                        format_args!("`{shown}` is not a tuple, so it cannot be taken apart here"),
                    )?,
                )?;
                self.mark_rejected_tuple(pat)?;
                materialize::sequence(budget, items, |_| materialize::error_type(budget))?
            }
        })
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
        mut input: StructPattern,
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
            let Some(field_name) = self.struct_pattern_field_name(arg)? else {
                input.field_rejected = true;
                self.mark_pattern(arg.pat, input.shared.as_deref().map(Vec::as_slice))?;
                continue;
            };
            let Some(index) = named(self.checker.budget, &input.fields, &field_name)? else {
                self.checker.error(
                    "unknown-field",
                    self.checker.ast.pat(arg.pat).span,
                    format_text(
                        self.checker.budget,
                        format_args!("`{}` has no field `{field_name}`", input.name),
                    )?,
                )?;
                input.field_rejected = true;
                self.mark_pattern(arg.pat, input.shared.as_deref().map(Vec::as_slice))?;
                continue;
            };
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
                self.mark_names(arg.pat, input.shared.as_deref().map(Vec::as_slice), true)?;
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
            let index = u32::try_from(index).map_err(|_| self.checker.budget.overflow_error())?;
            push_node(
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
        if !input.args.rest && !input.field_rejected {
            self.reject_missing_fields(&input, &covered)?;
        }
        let resolution = match input.owner {
            FieldOwner::Struct(id) => PatRes::Struct {
                id,
                fields: mapping,
            },
            FieldOwner::Variant(enumeration, variant) => PatRes::Variant {
                enumeration,
                variant,
                fields: mapping,
            },
        };
        self.checker
            .insert_pattern_resolution(input.pat, resolution)?;
        Ok(())
    }

    fn struct_pattern_field_name(&mut self, arg: &ast::PatArg) -> CheckResult<Option<String>> {
        if let Some(label) = &arg.label {
            return Ok(Some(copy_text(self.checker.budget, &label.text)?));
        }
        if let ast::PatKind::Path {
            segments,
            args: None,
        } = &self.checker.ast.pat(arg.pat).kind
            && segments.len() == 1
        {
            return Ok(Some(copy_text(self.checker.budget, &segments[0].text)?));
        }
        self.checker.error(
            "struct-pattern-field",
            self.checker.ast.pat(arg.pat).span,
            "struct patterns take `field` or `field: pattern`",
        )?;
        Ok(None)
    }

    fn reject_missing_fields(
        &mut self,
        input: &StructPattern,
        covered: &HashSet<usize>,
    ) -> CheckResult<()> {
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
}

fn shared_bindings(
    budget: &dyn Budget,
    bindings: &[(String, u32)],
) -> CheckResult<Rc<Vec<(String, u32)>>> {
    let copied = materialize::sequence(budget, bindings, |(name, slot)| {
        budget.nodes(1)?;
        Ok((copy_text(budget, name)?, *slot))
    })?;
    budget.nodes(1)?;
    Ok(Rc::new(copied))
}
