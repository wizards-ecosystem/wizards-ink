use super::*;
use crate::check::transaction::retire::{Retirement, add};
use crate::compiler_control::materialize::text_eq;

pub(super) type LocalLookup = (NameRes, Ty, bool, bool, bool);

impl Checker<'_> {
    pub(super) fn insert_name_res(&mut self, expr: ExprId, value: NameRes) -> CheckResult<()> {
        let storage = self.storage_root(value)?;
        self.tables.insert_in(
            |tables| &mut tables.name_res,
            expr,
            value,
            self.budget,
            &mut self.resources.tables,
            &self.table_storage.name_res,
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

    fn storage_root(&self, res: NameRes) -> CheckResult<Option<StorageRoot>> {
        self.budget.work(1)?;
        let Some(mut level) = self.bodies.len().checked_sub(1) else {
            return Ok(None);
        };
        let mut source = match res {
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

    pub(super) fn mark_used(&mut self, body: usize, local: usize) -> CheckResult<()> {
        if self.tables.active() {
            self.probes
                .observe_use(body, local, self.budget, &mut self.resources.probes)?;
        }
        let budget = self.budget;
        self.bodies.update_in(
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

    pub(super) fn fn_field(&mut self, recv: &Ty, name: &str) -> CheckResult<Option<(u32, Ty)>> {
        let Ty::Struct(id, ref args) = self.shallow(recv)? else {
            return Ok(None);
        };
        for (index, (field_name, field)) in self.world.struct_info(id).fields.iter().enumerate() {
            self.budget.work(1)?;
            if text_eq(self.budget, field_name, name)? {
                let field = self.instantiate_ty(field, args)?;
                return Ok(matches!(&field, Ty::Fn(..)).then_some((index as u32, field)));
            }
        }
        Ok(None)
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
        if code == "cannot-infer" && (self.hole_inside(span)? || self.already_failed(span)?) {
            return Ok(());
        }
        let diagnostic = crate::compiler_control::diagnostics::new_with(
            self.budget,
            Severity::Error,
            code,
            span,
            || message(self.budget),
        )?;
        self.push_diagnostic(diagnostic)
    }

    pub(super) fn show(&self, ty: &Ty) -> CheckResult<String> {
        display_in(
            &self.known(ty)?,
            &crate::check::types::WithParams {
                names: self.world,
                params: &self.generic_names,
            },
            self.budget,
        )
    }

    pub(super) fn check_body_result(
        &mut self,
        body: ExprId,
        body_ty: &Ty,
        ret: &Ty,
    ) -> CheckResult<()> {
        self.budget.work(1)?;
        if ret.is_unit() {
            let tail = match &self.ast.expr(body).kind {
                ExprKind::Block(block) => block.tail,
                _ => None,
            };
            if let Some(tail) = tail
                && self.ast.cut_short_in(self.budget, tail)?
            {
                return Ok(());
            }
            let span = tail
                .map(|t| self.ast.expr(t).span)
                .unwrap_or(self.ast.expr(body).span);
            self.push_obligation(self.copy_ty(body_ty)?, span, Requirement::Discarded)
        } else {
            self.unify_at(
                body_ty,
                ret,
                self.ast.expr(body).span,
                "this function's body",
            )
        }
    }

    pub(super) fn const_call_error(&mut self, span: Span) -> CheckResult<Ty> {
        self.error(
            "const-expr",
            span,
            "compile-time expressions can construct values but not call functions",
        )?;
        materialize::scalar_type(self.budget, Ty::Error)
    }

    pub(super) fn unify_at(
        &mut self,
        found: &Ty,
        expected: &Ty,
        span: Span,
        what: &str,
    ) -> CheckResult<()> {
        if let Err((a, b)) = self.unify(found, expected)? {
            let found = self.show(&a)?;
            let expected = self.show(&b)?;
            let mut contains_error = false;
            for offset in 0..expected.len() {
                self.budget.work(1)?;
                if expected.is_char_boundary(offset)
                    && crate::db::phase::scan::starts_with(
                        self.budget,
                        &expected[offset..],
                        "{error}",
                    )?
                {
                    contains_error = true;
                    break;
                }
            }
            let message = if contains_error {
                format_text(self.budget, format_args!("{what} has type {found}"))?
            } else {
                format_text(
                    self.budget,
                    format_args!("{what} has type {found}, but {expected} is required here"),
                )?
            };
            self.error("type-mismatch", span, message)?;
        }
        Ok(())
    }

    fn push_scope_span(&mut self, span: Span) -> CheckResult<()> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .scope_spans
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(
            self.budget,
            &mut self.scope_spans,
            &mut self.resources.scope_spans,
            required,
        )?;
        self.scope_spans.push(span);
        Ok(())
    }

    pub(super) fn push_body(&mut self, key: ExprId, ret: Ty, escaping: bool) -> CheckResult<()> {
        let storage = self.resources.body(self.budget)?;
        let scope = self.resources.scope(self.budget)?;
        self.budget.nodes(1)?;
        let mut scopes = Vec::new();
        reserve_vec(
            self.budget,
            &mut scopes,
            &mut self.resources.body[storage].scopes,
            1,
        )?;
        scopes.push(scope);
        self.push_scope_span(self.ast.expr(key).span)?;
        self.bodies.push_in(
            |bodies| bodies,
            BodyCtx {
                storage,
                key,
                ret,
                escaping,
                locals: Vec::new(),
                scopes,
                captures: Vec::new(),
                cells: HashSet::new(),
                capture_cells: HashSet::new(),
                loop_depth: 0,
            },
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.body_slots,
        )
    }

    fn report_unused_bindings(&mut self, body: &BodyCtx) -> CheckResult<()> {
        let mut all_used = true;
        for local in &body.locals {
            self.budget.work(1)?;
            if !local.used {
                all_used = false;
                break;
            }
        }
        if all_used || self.holds_a_mark(self.ast.expr(body.key).span)? {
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
            let diagnostic = crate::compiler_control::diagnostics::new(
                self.budget,
                Severity::Warning,
                "unused-binding",
                binding.decl,
                format_args!(
                    "`{}` is never used — write `_` if that is deliberate",
                    binding.name
                ),
            )?;
            self.push_diagnostic(diagnostic)?;
        }
        Ok(())
    }

    pub(super) fn pop_body(&mut self) -> CheckResult<()> {
        let current = self.body();
        let closure = self.bodies.len() > 1
            && matches!(self.ast.expr(current.key).kind, ExprKind::Closure { .. });
        let mut retired = 2;
        for value in [
            &current.ret as &dyn Retirement,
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
            materialize::sequence(self.budget, &body.locals, |local| self.resolve(&local.ty))?;
        self.budget.nodes(1)?;
        self.insert_body_info(
            body.key,
            BodyInfo {
                slots: u32::try_from(body.locals.len())
                    .map_err(|_| self.budget.overflow_error())?,
                slot_tys,
                param_bounds: self.param_bounds.copy_in(self.budget)?,
                cells: body.cells,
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

    pub(super) fn body(&self) -> &BodyCtx {
        self.bodies.last().expect("body")
    }

    pub(super) fn push_scope(&mut self, over: Span) -> CheckResult<()> {
        let scope = self.resources.scope(self.budget)?;
        let storage = self.body().storage;
        self.push_scope_span(over)?;
        self.bodies.push_in(
            |bodies| &mut bodies.last_mut().expect("body").scopes,
            scope,
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].scopes,
        )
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

    fn binding_exists(&self, name: &str) -> CheckResult<bool> {
        for (bound, _) in self.body().scopes.last().expect("scope").iter() {
            self.budget.work(1)?;
            if text_eq(self.budget, bound, name)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn push_local(&mut self, local: LocalInfo) -> CheckResult<u32> {
        self.budget.nodes(1)?;
        let slot =
            u32::try_from(self.body().locals.len()).map_err(|_| self.budget.overflow_error())?;
        let storage = self.body().storage;
        self.bodies.push_in(
            |bodies| &mut bodies.last_mut().expect("body").locals,
            local,
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.body[storage].locals,
        )?;
        Ok(slot)
    }

    fn push_bound_name(&mut self, name: &str, slot: u32) -> CheckResult<()> {
        self.budget.nodes(1)?;
        let name = copy_text(self.budget, name)?;
        let storage = self.body().scopes.last().expect("scope").storage;
        self.bodies.push_in(
            |bodies| {
                &mut bodies
                    .last_mut()
                    .expect("body")
                    .scopes
                    .last_mut()
                    .expect("scope")
                    .entries
            },
            (name, slot),
            self.budget,
            &mut self.resources.bodies,
            &mut self.resources.scopes[storage],
        )
    }

    fn push_binding(&mut self, binding: Binding) -> CheckResult<usize> {
        self.budget.nodes(1)?;
        let index = self.tables.bindings.len();
        resources::capacity(&self.table_storage.bindings, |capacity| {
            self.tables.push_in(
                |tables| &mut tables.bindings,
                binding,
                self.budget,
                &mut self.resources.tables,
                capacity,
            )
        })?;
        Ok(index)
    }

    pub(super) fn declare(
        &mut self,
        name: &str,
        assignable: bool,
        is_param: bool,
        ty: Ty,
        span: Span,
    ) -> CheckResult<u32> {
        let recovered_use = self.probes.recovered_use(span, self.budget)?;
        if name != "_" && self.binding_exists(name)? {
            self.error(
                "duplicate-binding",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{name}` is already defined in this scope — shadowing needs a new scope"
                    ),
                )?,
            )?;
        }
        let binding = self.push_binding(Binding {
            name: copy_text(self.budget, name)?,
            ty: self.copy_ty(&ty)?,
            decl: span,
            visible_from: self.visible_from.unwrap_or(span.start),
            over: *self.scope_spans.last().expect("scope"),
            assignable,
            is_param,
        })?;
        let nothing_known = matches!(ty, Ty::Error);
        let slot = self.push_local(LocalInfo {
            assignable,
            is_param,
            ty,
            binding: Some(binding),
            used: is_param || name.starts_with('_') || nothing_known || recovered_use,
        })?;
        self.push_bound_name(name, slot)?;
        Ok(slot)
    }

    pub(super) fn reserve_param(&mut self, inout: bool, ty: Ty) -> CheckResult<u32> {
        self.push_local(LocalInfo {
            assignable: inout,
            is_param: true,
            ty,
            binding: None,
            used: true,
        })
    }

    pub(super) fn reserve_hidden(&mut self, ty: Ty) -> CheckResult<u32> {
        self.push_local(LocalInfo {
            assignable: false,
            is_param: false,
            ty,
            binding: None,
            used: true,
        })
    }

    pub(super) fn attach_param_name(
        &mut self,
        slot: u32,
        name: &str,
        span: Span,
    ) -> CheckResult<()> {
        if self.binding_exists(name)? {
            self.error(
                "duplicate-binding",
                span,
                format_text(
                    self.budget,
                    format_args!(
                        "`{name}` is already defined in this scope — shadowing needs a new scope"
                    ),
                )?,
            )?;
        }
        let binding = self.push_binding(Binding {
            name: copy_text(self.budget, name)?,
            ty: self.copy_ty(&self.body().locals[slot as usize].ty)?,
            decl: span,
            visible_from: self.visible_from.unwrap_or(span.start),
            over: *self.scope_spans.last().expect("scope"),
            assignable: self.body().locals[slot as usize].assignable,
            is_param: true,
        })?;
        let budget = self.budget;
        self.bodies.update_in(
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

    pub(super) fn lookup_local(&mut self, name: &str) -> CheckResult<Option<LocalLookup>> {
        let top = self.bodies.len() - 1;
        for (index, capture) in self.bodies[top].captures.iter().enumerate() {
            self.budget.work(1)?;
            if text_eq(self.budget, &capture.name, name)? {
                return Ok(Some((
                    NameRes::Capture(index as u32),
                    self.copy_ty(&capture.ty)?,
                    capture.mutability == Mutability::Yes,
                    capture.is_fn_param,
                    true,
                )));
            }
        }
        let mut owner = None;
        'bodies: for level in (0..=top).rev() {
            self.budget.work(1)?;
            for scope in self.bodies[level].scopes.iter().rev() {
                self.budget.work(1)?;
                for (bound, slot) in scope.iter().rev() {
                    self.budget.work(1)?;
                    if text_eq(self.budget, bound, name)? {
                        owner = Some((level, *slot));
                        break 'bodies;
                    }
                }
            }
        }
        let Some((level, slot)) = owner else {
            return Ok(None);
        };
        self.mark_used(level, slot as usize)?;
        let local = &self.bodies[level].locals[slot as usize];
        let ty = self.copy_ty(&local.ty)?;
        let assignable = local.assignable;
        let is_fn_param = local.is_param && matches!(self.shallow(&local.ty)?, Ty::Fn(..));
        if level == top {
            return Ok(Some((
                NameRes::Local(slot),
                ty,
                assignable,
                is_fn_param,
                false,
            )));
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
            for (at, capture) in self.bodies[body].captures.iter().enumerate() {
                self.budget.work(1)?;
                if text_eq(self.budget, &capture.name, name)? {
                    existing = Some(at as u32);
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
                            self.insert_capture_cell(body - 1, capture)?
                        }
                    }
                }
                self.budget.nodes(1)?;
                let capture = CaptureInfo {
                    source,
                    name: copy_text(self.budget, name)?,
                    ty: self.copy_ty(&ty)?,
                    mutability,
                    is_fn_param,
                };
                let storage = self.bodies[body].storage;
                let at = u32::try_from(self.bodies[body].captures.len())
                    .map_err(|_| self.budget.overflow_error())?;
                self.bodies.push_in(
                    move |bodies| &mut bodies[body].captures,
                    capture,
                    self.budget,
                    &mut self.resources.bodies,
                    &mut self.resources.body[storage].captures,
                )?;
                at
            };
            source = CaptureSource::Capture(index);
        }
        Ok(Some((
            NameRes::Capture(index),
            ty,
            mutability == Mutability::Yes,
            is_fn_param,
            true,
        )))
    }
}
