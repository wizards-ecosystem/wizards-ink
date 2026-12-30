use std::collections::HashSet;

use crate::ast::ExprKind;
use crate::check::transaction::copy::BeforeImage;
use crate::check::transaction::retire::{self, Retirement, add, finish};
use crate::check::types::materialize::Controlled;
use crate::check::types::{PrepaidText, Ty, display_prepaid_in};
use crate::check::{
    Binding, BodyInfo, CaptureSource, ClosureInfo, MarkedName, NameRes, StorageRoot,
};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    Prepaid, RetirementPermit, copy_text, format_text, reserve_vec, text_eq,
};
use crate::diagnostics::Severity;
use wizir::ids::StructId;
use wizir::ids::{EnumId, ExprId, PatId};
use wizir::prelude::{OPTION, RESULT};
use wizir::span::Span;

use super::resources::{self, ScopeBindings};
use super::{
    BodyContext, CaptureInfo, CaptureKey, CheckResult, Checker, Declared, LocalInfo, Mutability,
    materialize,
};

struct BindingSpec<'name> {
    name: &'name str,
    ty: BindingTy<'name>,
    declaration: Span,
    visible_from: u32,
    over: Span,
    assignable: bool,
    parameter: bool,
}

impl BindingSpec<'_> {
    fn fail(self, budget: &dyn Budget, error: CompilerError) -> CheckResult<()> {
        match self.ty {
            BindingTy::Copy(_) => Err(error),
            BindingTy::Transfer(ty) => finish(budget, ty, Err(error)),
        }
    }
}

pub(super) enum FnField {
    Absent,
    Held(u32, Ty),
    Sealed(StructId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalOrigin {
    Parameter,
    Other,
}

enum BindingTy<'ty> {
    Copy(&'ty Ty),
    Transfer(Ty),
}

impl Checker<'_> {
    pub(super) fn insert_name_resolution(
        &mut self,
        expr: ExprId,
        value: NameRes,
    ) -> CheckResult<()> {
        if let Some(boundary) = self.recovery_boundary() {
            if let NameRes::Local(slot) = value
                && let Some(binding) = self.body().locals[slot as usize].binding
            {
                self.insert_marked_name(
                    expr,
                    MarkedName {
                        declaration: self.tables.bindings[binding].declaration,
                        boundary,
                    },
                )?;
            }
            return Ok(());
        }
        let storage = self.storage_root(value)?;
        self.tables.insert_in(
            |tables| &mut tables.name_resolutions,
            expr,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.name_resolutions,
        )?;
        match storage {
            Some(root) => self.tables.insert_in(
                |tables| &mut tables.storage_roots,
                expr,
                root,
                self.budget,
                &mut self.resources.tables,
                &self.table_storage.storage_roots,
            ),
            None => self.tables.remove_in(
                |tables| &mut tables.storage_roots,
                expr,
                self.budget,
                &mut self.resources.tables,
                &self.table_storage.storage_roots,
            ),
        }
    }

    pub(super) fn mark_used(&mut self, body: usize, local: usize) -> CheckResult<()> {
        if self.tables.active() {
            self.probes
                .observe_use(body, local, self.budget, &mut self.resources.probes)?;
        }
        let budget = self.budget;
        self.bodies.modify_in(
            move |bodies| &mut bodies[body].locals[local].used,
            |used| {
                budget.work(2)?;
                *used = true;
                Ok(())
            },
            self.budget,
            &mut self.resources.bodies,
        )
    }

    pub(super) fn insert_cell(&mut self, body: usize, slot: u32) -> CheckResult<()> {
        let storage = self.bodies[body].storage;
        self.bodies.include_in(
            move |bodies| &mut bodies[body].cells,
            slot,
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].cells,
        )
    }

    pub(super) fn insert_capture_cell(&mut self, body: usize, slot: u32) -> CheckResult<()> {
        let storage = self.bodies[body].storage;
        self.bodies.include_in(
            move |bodies| &mut bodies[body].capture_cells,
            slot,
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].capture_cells,
        )
    }

    pub(super) fn fn_field(&mut self, receiver: &Ty, name: &str) -> CheckResult<FnField> {
        let Ty::Struct(id, ref args) = self.shallow(receiver)? else {
            return Ok(FnField::Absent);
        };
        for (index, (field_name, field)) in self.world.struct_info(id).fields.iter().enumerate() {
            self.budget.work(1)?;
            if text_eq(self.budget, field_name, name)? {
                let field = self.instantiate_ty(field, args)?;
                return Ok(if !matches!(self.shallow(&field)?, Ty::Fn(..)) {
                    FnField::Absent
                } else if self.struct_is_sealed(id) {
                    FnField::Sealed(id)
                } else {
                    FnField::Held(index as u32, field)
                });
            }
        }
        Ok(FnField::Absent)
    }

    pub(super) fn error(
        &mut self,
        code: &'static str,
        span: Span,
        message: impl std::fmt::Display,
    ) -> CheckResult<()> {
        self.error_with(code, span, |budget| {
            format_text(budget, format_args!("{message}"))
        })
    }

    pub(super) fn error_with(
        &mut self,
        code: &'static str,
        span: Span,
        message: impl FnOnce(&dyn Budget) -> CheckResult<String>,
    ) -> CheckResult<()> {
        if code == "cannot-infer" && self.already_failed(span)? {
            return Ok(());
        }
        let budget = self.budget;
        self.push_diagnostic_with(|| {
            retire::diagnostic_with(budget, Severity::Error, code, span, || message(budget))
        })
    }

    pub(super) fn reject_resolved(
        &mut self,
        code: &'static str,
        span: Span,
        ty: &Ty,
        message: impl FnOnce(&dyn Budget, &str) -> CheckResult<String>,
    ) -> CheckResult<Ty> {
        let shown = self.show(ty)?;
        shown.retire_in(self.budget, |shown| {
            self.error(code, span, message(self.budget, shown)?)
        })?;
        materialize::error_type(self.budget)
    }

    pub(super) fn show(&self, ty: &Ty) -> CheckResult<PrepaidText> {
        let known = self.known(ty)?;
        let shown = display_prepaid_in(
            &known,
            &crate::check::types::WithParams {
                names: self.world,
                params: &self.generic_names,
            },
            self.budget,
        );
        match shown {
            Ok(shown) => {
                finish(self.budget, known, Ok(()))?;
                Ok(shown)
            }
            Err(error) => Err(retire::reject_owner(self.budget, known, error)),
        }
    }

    pub(super) fn check_body_result(
        &mut self,
        body: ExprId,
        body_ty: &Ty,
        return_type: &Ty,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        if self.shallow(return_type)?.is_unit() {
            let tail_of = |block: ExprId| match &self.ast.expr(block).kind {
                ExprKind::Block(block) => block.tail,
                _ => None,
            };
            // A test's parameter is bound in a block of its own around the written one.
            let tail = tail_of(body).and_then(|tail| {
                if self.ast.expr(tail).span == self.ast.expr(body).span {
                    tail_of(tail)
                } else {
                    Some(tail)
                }
            });
            if let Some(tail) = tail
                && self.ast.cut_short_in(self.budget, tail)?
            {
                return Ok(());
            }
            let span = match tail {
                Some(tail) => self.ast.statement_span_in(self.budget, tail)?,
                None => self.ast.expr(body).span,
            };
            self.push_discarded_obligation(self.copy_ty(body_ty)?, span)
        } else {
            self.flow_into(
                body,
                body_ty,
                return_type,
                self.ast.expr(body).span,
                "this function's body",
            )
        }
    }

    pub(super) fn const_call_error(&mut self, span: Span) -> CheckResult<Ty> {
        self.error(
            "const-expr",
            span,
            "a module constant or a default argument is evaluated before anything runs, so it \
             holds literals, constants, constructors, arithmetic and collections of those, and \
             calls no function (ADR-0021)",
        )?;
        materialize::error_type(self.budget)
    }

    pub(super) fn consume_as(
        &mut self,
        found: Ty,
        expected: fn(&dyn Budget) -> CheckResult<Ty>,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        let budget = self.budget;
        let result = (|| {
            let expected = expected(budget)?;
            let result = self.unify_at(&found, &expected, span, what);
            finish(budget, expected, result)
        })();
        finish(budget, found, result)
    }

    pub(super) fn unify_at(
        &mut self,
        found: &Ty,
        expected: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        let Err(mismatch) = self.unify(found, expected)? else {
            return Ok(());
        };
        let result = self.report_mismatch(&mismatch.0, &mismatch.1, span, what);
        finish(self.budget, mismatch, result)
    }

    pub(super) fn push_body(
        &mut self,
        key: ExprId,
        return_type: Ty,
        escaping: bool,
    ) -> CheckResult<()> {
        self.push_body_mode(key, return_type, escaping, self.recovery_boundary())
    }

    pub(super) fn push_body_mode(
        &mut self,
        key: ExprId,
        return_type: Ty,
        escaping: bool,
        recovery: Option<Span>,
    ) -> CheckResult<()> {
        let span = self.ast.expr(key).span;
        let storage = match self.resources.body(self.budget) {
            Ok(storage) => storage,
            Err(error) => return finish(self.budget, return_type, Err(error)),
        };
        if let Err(error) = self.budget.nodes(1) {
            return finish(self.budget, return_type, Err(error));
        }
        let mut scopes = match RetirementPermit::new(self.budget, 1) {
            Ok(permit) => permit.create(Vec::new),
            Err(error) => return finish(self.budget, return_type, Err(error)),
        };
        if let Err(error) = reserve_vec(
            self.budget,
            scopes.as_mut(),
            &mut self.resources.body[storage].scopes,
            1,
        ) {
            return reject_body_shell(self.budget, scopes, return_type, error);
        }
        let scope_span = match self.prepare_scope_span() {
            Ok(index) => index,
            Err(error) => return reject_body_shell(self.budget, scopes, return_type, error),
        };
        let prepared = match self.bodies.prepare_push_in(
            self.budget,
            |bodies| bodies,
            &mut self.resources.bodies,
            &mut self.resources.body_slots,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                return reject_body_shell(self.budget, scopes, return_type, error);
            }
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => {
                return reject_body_shell(self.budget, scopes, return_type, error);
            }
        };
        let scope = match self.resources.scope(self.budget) {
            Ok(scope) => scope,
            Err(error) => return reject_body_shell(self.budget, scopes, return_type, error),
        };
        producer.publish_with_transferred(scope, |scope| {
            scopes.as_mut().push(scope);
            BodyContext {
                storage,
                key,
                return_type,
                escaping,
                recovery,
                locals: Vec::new(),
                scopes: scopes.into_inner(),
                captures: Vec::new(),
                cells: HashSet::new(),
                capture_cells: HashSet::new(),
                loop_depth: 0,
            }
        })?;
        self.commit_scope_span(scope_span, span);
        Ok(())
    }

    pub(super) fn pop_body(&mut self) -> CheckResult<()> {
        let current = self.body();
        if current.recovery.is_some() {
            let retired = current.retirement_work_in(self.budget)?;
            self.budget.work(add(self.budget, retired, 2)?)?;
            self.scope_spans.pop();
            self.bodies
                .pop_in(|bodies| bodies, self.budget, &mut self.resources.bodies)?;
            return Ok(());
        }
        let closure = self.bodies.len() > 1
            && matches!(self.ast.expr(current.key).kind, ExprKind::Closure { .. });
        let mut retired = 2;
        for value in [
            &current.return_type as &dyn Retirement,
            &current.locals,
            &current.scopes,
            &current.captures,
        ] {
            retired = add(self.budget, retired, value.retirement_work_in(self.budget)?)?;
        }
        if !closure {
            retired = add(
                self.budget,
                retired,
                current.capture_cells.retirement_work_in(self.budget)?,
            )?;
        }
        self.budget.work(add(self.budget, retired, 2)?)?;
        self.scope_spans.pop();
        let body = self
            .bodies
            .pop_in(|bodies| bodies, self.budget, &mut self.resources.bodies)?
            .expect("body");
        self.report_unused_bindings(&body)?;
        let slot_tys =
            materialize::sequence(self.budget, &body.locals, |local| self.copy_ty(&local.ty))?;
        self.budget.nodes(1)?;
        let prepared = self
            .body_keys
            .prepare_push_in(self.budget, &mut self.resources.body_keys)?;
        prepared.producer()?.publish(|| body.key)?;
        self.insert_body_info(
            body.key,
            BodyInfo {
                slots: u32::try_from(body.locals.len())
                    .map_err(|_| self.budget.overflow_error())?,
                slot_tys,
                param_bounds: self.param_bounds.copy_in(self.budget)?,
                cells: body.cells,
                entry_captures: Vec::new(),
            },
        )?;
        if closure {
            self.budget.nodes(1)?;
            let captures = materialize::sequence(self.budget, &body.captures, |capture| {
                self.budget.work(1)?;
                self.budget.nodes(1)?;
                Ok(capture.source)
            })?;
            self.insert_closure_info(
                body.key,
                ClosureInfo {
                    escaping: body.escaping,
                    captures,
                    capture_cells: body.capture_cells,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn body(&self) -> &BodyContext {
        self.bodies.last().expect("body")
    }

    pub(super) fn push_scope(&mut self, over: Span) -> CheckResult<()> {
        let scope = self.resources.scope(self.budget)?;
        let storage = self.body().storage;
        self.push_scope_span(over)?;
        let prepared = self.bodies.prepare_push_in(
            self.budget,
            |bodies| &mut bodies.last_mut().expect("body").scopes,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].scopes,
        )?;
        prepared.publish_transferred(scope)
    }

    pub(super) fn pop_scope(&mut self) -> CheckResult<()> {
        let retired = self
            .body()
            .scopes
            .last()
            .expect("scope")
            .retirement_work_in(self.budget)?;
        self.budget.work(add(self.budget, retired, 3)?)?;
        self.scope_spans.pop();
        self.bodies.pop_in(
            |bodies| &mut bodies.last_mut().expect("body").scopes,
            self.budget,
            &mut self.resources.bodies,
        )?;
        Ok(())
    }

    pub(super) fn binding_exists(&self, name: &str) -> CheckResult<bool> {
        self.binding_exists_from(0, name)
    }

    pub(super) fn binding_exists_from(&self, start: usize, name: &str) -> CheckResult<bool> {
        let scope = self.body().scopes.last().expect("scope");
        for (bound, _) in &scope.entries[start..] {
            self.budget.work(1)?;
            if text_eq(self.budget, bound, name)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn push_scope_binding(
        &mut self,
        name: &str,
        binding: resources::ScopeBinding,
    ) -> CheckResult<()> {
        self.budget.nodes(1)?;
        let storage = self.body().scopes.last().expect("scope").storage;
        let budget = self.budget;
        let prepared = self.bodies.prepare_push_in(
            budget,
            |bodies| {
                &mut bodies
                    .last_mut()
                    .expect("body")
                    .scopes
                    .last_mut()
                    .expect("scope")
                    .entries
            },
            &mut self.resources.bodies,
            &mut self.resources.scopes[storage],
        )?;
        prepared
            .producer()?
            .try_publish(|| Ok((copy_text(budget, name)?, binding)))
    }

    pub(super) fn declare(
        &mut self,
        name: &str,
        assignable: bool,
        parameter: bool,
        ty: Ty,
        span: Span,
        pat: PatId,
    ) -> CheckResult<u32> {
        let recovered_use = self.probes.recovered_use(Declared::Pat(pat), self.budget)?;
        if name != "_" && self.binding_exists(name)? {
            self.report_duplicate_binding(name, span)?;
        }
        let binding = if self.ast.is_generated_pat(pat) {
            None
        } else {
            Some(self.push_binding(BindingSpec {
                name,
                ty: BindingTy::Copy(&ty),
                declaration: span,
                visible_from: self.visible_from.unwrap_or(span.start),
                over: *self.scope_spans.last().expect("scope"),
                assignable,
                parameter,
            })?)
        };
        let nothing_known = matches!(ty, Ty::Error);
        let origin = if parameter {
            LocalOrigin::Parameter
        } else {
            LocalOrigin::Other
        };
        // `#` begins a name a generated wrapper or codec binds (ADR-0229): no program wrote it to use.
        let unjudged = name.starts_with(['_', '#']);
        let slot = self.push_local(
            assignable,
            origin,
            ty,
            binding,
            parameter || unjudged || nothing_known || recovered_use,
        )?;
        self.push_bound_name(name, slot)?;
        Ok(slot)
    }

    pub(super) fn reserve_param(&mut self, inout: bool, ty: Ty) -> CheckResult<u32> {
        self.push_local(inout, LocalOrigin::Parameter, ty, None, true)
    }

    pub(super) fn reserve_hidden(&mut self, ty: Ty) -> CheckResult<u32> {
        self.push_local(false, LocalOrigin::Other, ty, None, true)
    }

    pub(super) fn attach_param_name(
        &mut self,
        slot: u32,
        name: &str,
        span: Span,
        generated: bool,
    ) -> CheckResult<()> {
        if self.binding_exists(name)? {
            self.report_duplicate_binding(name, span)?;
        }
        if generated {
            return self.push_bound_name(name, slot);
        }
        let local_ty = self.copy_ty(&self.body().locals[slot as usize].ty)?;
        let binding = self.push_binding(BindingSpec {
            name,
            ty: BindingTy::Transfer(local_ty),
            declaration: span,
            visible_from: self.visible_from.unwrap_or(span.start),
            over: *self.scope_spans.last().expect("scope"),
            assignable: self.body().locals[slot as usize].assignable,
            parameter: true,
        })?;
        let budget = self.budget;
        self.bodies.modify_in(
            move |bodies| &mut bodies.last_mut().expect("body").locals[slot as usize].binding,
            |current| {
                budget.work(2)?;
                *current = Some(binding);
                Ok(())
            },
            self.budget,
            &mut self.resources.bodies,
        )?;
        self.push_bound_name(name, slot)
    }

    pub(super) fn binds_local(&self, name: &str) -> CheckResult<bool> {
        let top = self.bodies.len() - 1;
        for capture in &self.bodies[top].captures {
            self.budget.work(1)?;
            if capture.key.names(self.budget, name)? {
                return Ok(true);
            }
        }
        for level in (0..=top).rev() {
            self.budget.work(1)?;
            for scope in self.bodies[level].scopes.iter().rev() {
                self.budget.work(1)?;
                for (bound, _) in scope {
                    self.budget.work(1)?;
                    if text_eq(self.budget, bound, name)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// The closure just pushed takes the enclosing dictionaries as its first captures, in order.
    pub(super) fn capture_dictionaries(&mut self) -> CheckResult<()> {
        if self.recovery_boundary().is_some() {
            return Ok(());
        }
        let top = self.bodies.len() - 1;
        let escaping = self.bodies[top].escaping;
        for index in 0..self.witnesses.len() {
            self.budget.work(1)?;
            let bound = u32::try_from(index).map_err(|_| self.budget.overflow_error())?;
            let source = if top == 1 {
                let params =
                    u32::try_from(self.params.len()).map_err(|_| self.budget.overflow_error())?;
                CaptureSource::Local(
                    params
                        .checked_add(bound)
                        .ok_or_else(|| self.budget.overflow_error())?,
                )
            } else {
                CaptureSource::Capture(bound)
            };
            if !escaping {
                match source {
                    CaptureSource::Local(slot) => self.insert_cell(top - 1, slot)?,
                    CaptureSource::Capture(capture) => {
                        self.insert_capture_cell(top - 1, capture)?;
                    }
                }
            }
            let ty = materialize::dictionary_type(self.budget)?;
            self.budget.nodes(1)?;
            let storage = self.bodies[top].storage;
            let prepared = match self.bodies.prepare_push_in(
                self.budget,
                move |bodies| &mut bodies[top].captures,
                &mut self.resources.bodies,
                &mut self.resources.body[storage].captures,
            ) {
                Ok(prepared) => prepared,
                Err(error) => return finish(self.budget, ty, Err(error)),
            };
            let producer = match prepared.producer() {
                Ok(producer) => producer,
                Err(error) => return finish(self.budget, ty, Err(error)),
            };
            producer.publish(|| CaptureInfo {
                source,
                key: CaptureKey::Dictionary(bound),
                ty,
                mutability: Mutability::Declared,
            })?;
        }
        Ok(())
    }

    pub(super) fn lookup_local(&mut self, name: &str) -> CheckResult<Option<(NameRes, Ty)>> {
        let top = self.bodies.len() - 1;
        let mut owner = None;
        'bodies: for level in (0..=top).rev() {
            self.budget.work(1)?;
            for scope in self.bodies[level].scopes.iter().rev() {
                self.budget.work(1)?;
                for (bound, binding) in scope.iter().rev() {
                    self.budget.work(1)?;
                    if text_eq(self.budget, bound, name)? {
                        let resources::ScopeBinding::Local(slot) = binding else {
                            return Ok(None);
                        };
                        owner = Some((level, *slot));
                        break 'bodies;
                    }
                }
            }
        }
        let Some((level, slot)) = owner else {
            return Ok(None);
        };
        if level != top && self.recovery_boundary().is_some() {
            return Ok(None);
        }
        self.mark_used(level, slot as usize)?;
        let local = &self.bodies[level].locals[slot as usize];
        let ty = self.copy_ty(&local.ty)?;
        let assignable = local.assignable;
        if level == top {
            return Ok(Some((NameRes::Local(slot), ty)));
        }
        let mut all_nonescaping = true;
        for body in &self.bodies[level + 1..=top] {
            self.budget.work(1)?;
            if body.escaping {
                all_nonescaping = false;
                break;
            }
        }
        let mutability = match (assignable, all_nonescaping) {
            (false, _) => Mutability::Declared,
            (true, false) => Mutability::Copied,
            (true, true) => Mutability::Yes,
        };
        let mut source = CaptureSource::Local(slot);
        let mut index = 0;
        for body in level + 1..=top {
            self.budget.work(1)?;
            let mut existing = None;
            for (index, capture) in self.bodies[body].captures.iter().enumerate() {
                self.budget.work(1)?;
                if capture.key.names(self.budget, name)? {
                    existing = Some(index as u32);
                    break;
                }
            }
            index = if let Some(found) = existing {
                found
            } else {
                if !self.bodies[body].escaping {
                    match source {
                        CaptureSource::Local(slot) => self.insert_cell(body - 1, slot)?,
                        CaptureSource::Capture(capture) => {
                            self.insert_capture_cell(body - 1, capture)?;
                        }
                    }
                }
                self.budget.nodes(1)?;
                let storage = self.bodies[body].storage;
                let position = u32::try_from(self.bodies[body].captures.len())
                    .map_err(|_| self.budget.overflow_error())?;
                let budget = self.budget;
                let prepared = self.bodies.prepare_push_in(
                    budget,
                    move |bodies| &mut bodies[body].captures,
                    &mut self.resources.bodies,
                    &mut self.resources.body[storage].captures,
                )?;
                prepared.producer()?.try_publish(|| {
                    Ok(CaptureInfo {
                        source,
                        key: CaptureKey::Name(copy_text(budget, name)?),
                        ty: ty.copy_in(budget)?,
                        mutability,
                    })
                })?;
                position
            };
            source = CaptureSource::Capture(index);
        }
        Ok(Some((NameRes::Capture(index), ty)))
    }

    fn storage_root(&self, resolution: NameRes) -> CheckResult<Option<StorageRoot>> {
        self.budget.work(1)?;
        let Some(mut level) = self.bodies.len().checked_sub(1) else {
            return Ok(None);
        };
        let mut source = match resolution {
            NameRes::Local(slot) => CaptureSource::Local(slot),
            NameRes::Capture(index) => CaptureSource::Capture(index),
            _ => return Ok(None),
        };
        loop {
            self.budget.work(1)?;
            match source {
                CaptureSource::Local(slot) => {
                    return Ok(Some(StorageRoot {
                        body: self.bodies[level].key,
                        slot,
                    }));
                }
                CaptureSource::Capture(index) => {
                    source = self.bodies[level].captures[index as usize].source;
                    level = level
                        .checked_sub(1)
                        .expect("a capture has an enclosing body");
                }
            }
        }
    }

    fn report_mismatch(
        &mut self,
        found: &Ty,
        expected: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        let found_ty = self.known(found)?;
        let result = (|| {
            let expected_ty = self.known(expected)?;
            let result = self.report_known_mismatch(&found_ty, &expected_ty, span, what);
            finish(self.budget, expected_ty, result)
        })();
        finish(self.budget, found_ty, result)
    }

    fn prepare_scope_span(&mut self) -> CheckResult<usize> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let index = self.scope_spans.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.scope_spans,
            &mut self.resources.scope_spans,
            required,
        )?;
        Ok(index)
    }

    fn commit_scope_span(&mut self, index: usize, span: Span) {
        assert_eq!(
            self.scope_spans.len(),
            index,
            "changed prepared scope spans"
        );
        debug_assert!(self.scope_spans.len() < self.scope_spans.capacity());
        self.scope_spans.push(span);
    }

    fn report_unused_bindings(&mut self, body: &BodyContext) -> CheckResult<()> {
        let mut all_used = true;
        for local in &body.locals {
            self.budget.work(1)?;
            if !local.used {
                all_used = false;
                break;
            }
        }
        let span = self.ast.expr(body.key).span;
        if all_used || self.holds_a_mark(span)? || self.ast.cut_short_within(self.budget, span)? {
            return Ok(());
        }
        for local in &body.locals {
            self.budget.work(1)?;
            if local.used
                || self.world.is_linear_in(
                    self.budget,
                    self.module_id,
                    &self.resolve(&local.ty)?,
                    &self.param_bounds,
                )?
            {
                continue;
            }
            let Some(binding) = local.binding.map(|binding| &self.tables.bindings[binding]) else {
                continue;
            };
            let diagnostic = retire::diagnostic(
                self.budget,
                Severity::Warning,
                "unused-binding",
                binding.declaration,
                format_args!(
                    "`{}` is never used: write `_` if that is deliberate",
                    binding.name
                ),
            )?;
            self.push_diagnostic(diagnostic)?;
        }
        Ok(())
    }

    fn push_scope_span(&mut self, span: Span) -> CheckResult<()> {
        let index = self.prepare_scope_span()?;
        self.commit_scope_span(index, span);
        Ok(())
    }

    pub(super) fn report_duplicate_binding(&mut self, name: &str, span: Span) -> CheckResult<()> {
        self.error(
            "duplicate-binding",
            span,
            format_text(
                self.budget,
                format_args!(
                    "`{name}` is already defined in this scope: shadowing needs a new scope"
                ),
            )?,
        )
    }

    fn push_binding(&mut self, binding: BindingSpec<'_>) -> CheckResult<usize> {
        self.budget.nodes(1)?;
        let index = self.tables.bindings.len();
        let budget = self.budget;
        resources::capacity(&self.table_storage.bindings, |capacity| {
            let prepared = match self.tables.prepare_push_in(
                budget,
                |tables| &mut tables.bindings,
                &mut self.resources.tables,
                capacity,
            ) {
                Ok(prepared) => prepared,
                Err(error) => return binding.fail(budget, error),
            };
            let producer = match prepared.producer() {
                Ok(producer) => producer,
                Err(error) => return binding.fail(budget, error),
            };
            producer.try_publish(|| {
                Ok(Binding {
                    name: copy_text(budget, binding.name)?,
                    ty: match binding.ty {
                        BindingTy::Copy(ty) => ty.copy_in(budget)?,
                        BindingTy::Transfer(ty) => ty,
                    },
                    declaration: binding.declaration,
                    visible_from: binding.visible_from,
                    over: binding.over,
                    assignable: binding.assignable,
                    parameter: binding.parameter,
                })
            })
        })?;
        Ok(index)
    }

    fn push_local(
        &mut self,
        assignable: bool,
        origin: LocalOrigin,
        ty: Ty,
        binding: Option<usize>,
        used: bool,
    ) -> CheckResult<u32> {
        self.budget.nodes(1)?;
        let slot =
            u32::try_from(self.body().locals.len()).map_err(|_| self.budget.overflow_error())?;
        let storage = self.body().storage;
        let prepared = match self.bodies.prepare_push_in(
            self.budget,
            |bodies| &mut bodies.last_mut().expect("body").locals,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].locals,
        ) {
            Ok(prepared) => prepared,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        let producer = match prepared.producer() {
            Ok(producer) => producer,
            Err(error) => return finish(self.budget, ty, Err(error)),
        };
        producer.publish(|| LocalInfo {
            assignable,
            parameter: origin == LocalOrigin::Parameter,
            ty,
            binding,
            used,
        })?;
        Ok(slot)
    }

    fn push_bound_name(&mut self, name: &str, slot: u32) -> CheckResult<()> {
        self.push_scope_binding(name, resources::ScopeBinding::Local(slot))
    }

    fn report_known_mismatch(
        &mut self,
        found: &Ty,
        expected: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        let contains_error = self.unifier.mentions_error_in(expected, self.budget)?;
        let help = if contains_error {
            None
        } else {
            mismatch_help(self.budget, found, expected)?
        };
        let found = display_prepaid_in(
            found,
            &crate::check::types::WithParams {
                names: self.world,
                params: &self.generic_names,
            },
            self.budget,
        )?;
        let expected = display_prepaid_in(
            expected,
            &crate::check::types::WithParams {
                names: self.world,
                params: &self.generic_names,
            },
            self.budget,
        )?;
        found.retire_in(self.budget, |found| {
            expected.retire_in(self.budget, |expected| {
                let budget = self.budget;
                let mut diagnostic =
                    retire::diagnostic_with(budget, Severity::Error, "type-mismatch", span, || {
                        if contains_error {
                            format_text(budget, format_args!("{what} has type {found}"))
                        } else {
                            format_text(
                                budget,
                                format_args!(
                                    "{what} has type {found}, but {expected} is required here"
                                ),
                            )
                        }
                    })?;
                match help {
                    Some(MismatchHelp::WrapSome) => retire::push_lone_fixit(
                        budget,
                        &mut diagnostic,
                        format_args!("a value is never an Option by itself: write `Some(...)`"),
                    )?,
                    Some(MismatchHelp::MayBeNone) => retire::push_lone_fixit(
                        budget,
                        &mut diagnostic,
                        format_args!(
                            "the value may be `None`: give a default with `?? value`, or match on it"
                        ),
                    )?,
                    Some(MismatchHelp::MayFail) => retire::push_lone_fixit(
                        budget,
                        &mut diagnostic,
                        format_args!(
                            "this may be an `Err`: propagate it with `try` from a function that returns a `Result`, or match on it"
                        ),
                    )?,
                    Some(MismatchHelp::Convert) => retire::push_lone_fixit(
                        budget,
                        &mut diagnostic,
                        format_args!("numbers never convert by themselves: write `{expected}(...)`"),
                    )?,
                    None => {}
                }
                self.push_diagnostic(diagnostic)
            })
        })
    }
}

enum MismatchHelp {
    WrapSome,
    MayBeNone,
    MayFail,
    Convert,
}

/// The one local fix for a mismatch a learner meets often, where there is one.
fn mismatch_help(
    budget: &dyn Budget,
    found: &Ty,
    expected: &Ty,
) -> CheckResult<Option<MismatchHelp>> {
    let meter = Controlled(budget);
    if let Some(wanted) = inner(expected, OPTION)
        && found.equal_with(wanted, &meter)?
    {
        return Ok(Some(MismatchHelp::WrapSome));
    }
    if let Some(held) = inner(found, OPTION)
        && held.equal_with(expected, &meter)?
    {
        return Ok(Some(MismatchHelp::MayBeNone));
    }
    if let Some(held) = inner(found, RESULT)
        && held.equal_with(expected, &meter)?
    {
        return Ok(Some(MismatchHelp::MayFail));
    }
    let numeric = |ty: &Ty| matches!(ty, Ty::Int | Ty::Float | Ty::Fixed(_) | Ty::Raw(_));
    Ok((numeric(found) && numeric(expected)).then_some(MismatchHelp::Convert))
}

fn inner(ty: &Ty, id: EnumId) -> Option<&Ty> {
    match ty {
        Ty::Enum(enumeration, args) if *enumeration == id => args.first(),
        _ => None,
    }
}

fn reject_body_shell(
    budget: &dyn Budget,
    scopes: Prepaid<Vec<ScopeBindings>>,
    return_type: Ty,
    error: CompilerError,
) -> CheckResult<()> {
    let result = finish(budget, scopes.into_inner(), Err(error));
    finish(budget, return_type, result)
}
