use std::collections::HashMap;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::types::{FnId, ModuleId};
use crate::span::Span;
use crate::vm::code::{
    Body, BodyId, CleanupDrop, CleanupPlan, FailureMetadata, Mode as OperandMode, Op, Operand,
    OwnershipClass, ParamDecl, ParamMode, Reg, Root, ScalarType,
};

use super::{Compiler, FrameBuilder, ScalarState, is_scalar_ty, param_mode, scalar_type};

/// Everything one body needs to be compiled. `info_key` is the checker's key
/// for the frame layout: a closure's is its expression, not its block.
struct BodyPlan {
    module: ModuleId,
    body: ExprId,
    info_key: ExprId,
    bounds_key: ExprId,
    params: Vec<ParamDecl>,
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    /// The function whose Copy plan this body runs.
    copy_variant: Option<FnId>,
    result_scalar: Option<ScalarType>,
    span: Span,
    closure: Option<ExprId>,
    patterns: Vec<PatId>,
}

pub(super) enum Pending {
    Fn {
        id: BodyId,
        fn_id: FnId,
        copy: bool,
    },
    /// A test, a constant, a default argument: a body with no parameters.
    Body {
        id: BodyId,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    },
    Closure {
        id: BodyId,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    },
}

impl Compiler<'_> {
    pub(super) fn reserve_checked_bodies(&mut self) {
        let checked = self.checked;
        for index in 0..checked.world.fns.len() {
            let info = &checked.world.fns[index];
            self.lexical_fns
                .insert((info.module, info.body), FnId(index as u32));
            let id = self.reserve(info.name.clone(), info.module, info.span);
            self.program.fns.push(id);
            self.pending.push(Pending::Fn {
                id,
                fn_id: FnId(index as u32),
                copy: false,
            });
        }
        for index in 0..checked.world.tests.len() {
            let info = &checked.world.tests[index];
            let id = self.reserve(format!("test \"{}\"", info.name), info.module, info.span);
            self.program.tests.push(id);
            self.pending.push(Pending::Body {
                id,
                module: info.module,
                body: info.body,
                bounds_key: info.body,
                params: 0,
                lexical_fn: None,
                copy_variant: None,
            });
        }
        for index in 0..checked.world.consts.len() {
            let info = &checked.world.consts[index];
            let id = self.reserve(info.name.clone(), info.module, info.span);
            self.program.consts.push(id);
            self.pending.push(Pending::Body {
                id,
                module: info.module,
                body: info.value,
                bounds_key: info.value,
                params: 0,
                lexical_fn: None,
                copy_variant: None,
            });
        }
    }

    pub(super) fn reserve_copy_bodies(&mut self) {
        let checked = self.checked;
        for index in 0..checked.world.fns.len() {
            let fn_id = FnId(index as u32);
            let copy = checked.copy_bounds(fn_id).map(|_| {
                let info = &checked.world.fns[index];
                let id = self.reserve(info.name.clone(), info.module, info.span);
                self.program.copy_of.insert(id, self.program.fns[index]);
                self.pending.push(Pending::Fn {
                    id,
                    fn_id,
                    copy: true,
                });
                id
            });
            self.program.copy_fns.push(copy);
        }
    }

    pub(super) fn compile_pending_bodies(&mut self) {
        while let Some(job) = self.pending.pop() {
            self.compile_pending(job);
        }
    }

    /// The body for a closure expression, compiled once and shared: under the
    /// Copy plan of the function named, when one is.
    pub(super) fn closure_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        copy_variant: Option<FnId>,
    ) -> BodyId {
        let key = (module.0, expr.0, copy_variant.is_some());
        if let Some(id) = self.closures.get(&key) {
            return *id;
        }
        let general = copy_variant.map(|_| self.closure_body(module, expr, None));
        let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind else {
            unreachable!("closure body of a non-closure")
        };
        let (params, body) = (params.len() as u32, *body);
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("fn(..)".to_string(), module, span);
        self.closures.insert(key, id);
        if let Some(general) = general {
            self.program.copy_of.insert(id, general);
        }
        let lexical_fn = self.frame().lexical_fn;
        self.pending.push(Pending::Closure {
            id,
            module,
            expr,
            body,
            params,
            lexical_fn,
            copy_variant,
        });
        id
    }

    /// A default argument runs in its callee's module, in its own frame, under
    /// the callee's Copy plan when the call enters it.
    pub(super) fn default_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        bounds_key: ExprId,
        copy_variant: Option<FnId>,
    ) -> BodyId {
        let key = (module.0, expr.0, copy_variant.is_some());
        if let Some(id) = self.defaults.get(&key) {
            return *id;
        }
        let general = copy_variant.map(|_| self.default_body(module, expr, bounds_key, None));
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("default".to_string(), module, span);
        self.defaults.insert(key, id);
        if let Some(general) = general {
            self.program.copy_of.insert(id, general);
        }
        let lexical_fn = self.lexical_fns.get(&(module, bounds_key)).copied();
        if let Some(function) = lexical_fn {
            self.program.default_fns.insert(id, function);
        }
        self.pending.push(Pending::Body {
            id,
            module,
            body: expr,
            bounds_key,
            params: 0,
            lexical_fn,
            copy_variant,
        });
        id
    }

    fn reserve(&mut self, name: String, module: ModuleId, span: Span) -> BodyId {
        self.program.bodies.push(Body {
            failure_metadata: None,
            name,
            module,
            span,
            site: None,
            params: Vec::new(),
            captures: Vec::new(),
            registers: 0,
            scalar: Vec::new(),
            scalar_types: Vec::new(),
            scalar_results: Vec::new(),
            result_ownership: Vec::new(),
            result_scalar: None,

            unwind: Vec::new(),
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            code: Vec::new(),
            spans: Vec::new(),
        });
        BodyId(self.program.bodies.len() as u32 - 1)
    }

    fn compile_pending(&mut self, job: Pending) {
        let (id, plan) = match job {
            Pending::Fn { id, fn_id, copy } => (id, self.function_plan(fn_id, copy)),
            Pending::Body {
                id,
                module,
                body,
                bounds_key,
                params,
                lexical_fn,
                copy_variant,
            } => (
                id,
                self.body_plan(module, body, bounds_key, params, lexical_fn, copy_variant),
            ),
            Pending::Closure {
                id,
                module,
                expr,
                body,
                params,
                lexical_fn,
                copy_variant,
            } => (
                id,
                self.closure_plan(module, expr, body, params, lexical_fn, copy_variant),
            ),
        };
        self.compile_body(id, plan);
    }

    fn function_plan(&self, fn_id: FnId, copy: bool) -> BodyPlan {
        let info = self.checked.world.fn_info(fn_id);
        let (module, body, span) = (info.module, info.body, info.span);
        let params = info.params.len() as u32;
        let result_scalar = scalar_type(&info.ret);
        let copy_variant = copy.then_some(fn_id);
        let bounds = match copy_variant {
            Some(function) => self
                .checked
                .copy_bounds(function)
                .expect("a Copy body has its bounds"),
            None => &info.bounds,
        };
        BodyPlan {
            module,
            body,
            info_key: body,
            bounds_key: body,
            params: info
                .params
                .iter()
                .map(|param| ParamDecl {
                    mode: param_mode(param.inout, param.read),
                    ownership: self.ownership_class(module, &param.ty, bounds),
                })
                .chain(info.witnesses.iter().map(|_| ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: OwnershipClass::Counted,
                }))
                .collect(),
            dictionaries: Some(params),
            lexical_fn: Some(fn_id),
            copy_variant,
            result_scalar,
            span,
            closure: None,
            patterns: info.params.iter().map(|param| param.pattern).collect(),
        }
    }

    fn body_plan(
        &self,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    ) -> BodyPlan {
        let span = self.ast(module).expr(body).span;
        let result_scalar = self
            .tables(module)
            .expr_tys
            .get(&body)
            .and_then(scalar_type);
        BodyPlan {
            module,
            body,
            info_key: body,
            bounds_key,
            params: self
                .tables(module)
                .bodies
                .get(&body)
                .into_iter()
                .flat_map(|info| {
                    info.slot_tys
                        .iter()
                        .take(params as usize)
                        .map(|ty| ParamDecl {
                            mode: ParamMode::ByValue,
                            ownership: self.ownership_class(
                                module,
                                ty,
                                self.copy_bounds(copy_variant).unwrap_or(&info.param_bounds),
                            ),
                        })
                })
                .collect(),
            dictionaries: None,
            lexical_fn,
            copy_variant,
            result_scalar,
            span,
            closure: None,
            patterns: Vec::new(),
        }
    }

    fn closure_plan(
        &self,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        copy_variant: Option<FnId>,
    ) -> BodyPlan {
        let span = self.ast(module).expr(expr).span;
        let result_scalar = self
            .tables(module)
            .expr_tys
            .get(&body)
            .and_then(scalar_type);
        BodyPlan {
            module,
            body,
            info_key: expr,
            bounds_key: expr,
            params: self.tables(module).bodies[&expr]
                .slot_tys
                .iter()
                .take(params as usize)
                .map(|ty| ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: self.ownership_class(
                        module,
                        ty,
                        self.copy_bounds(copy_variant)
                            .unwrap_or(&self.tables(module).bodies[&expr].param_bounds),
                    ),
                })
                .collect(),
            dictionaries: None,
            lexical_fn,
            copy_variant,
            result_scalar,
            span,
            closure: Some(expr),
            patterns: match &self.ast(module).expr(expr).kind {
                ast::ExprKind::Closure { params, .. } => {
                    params.iter().map(|param| param.pattern).collect()
                }
                _ => Vec::new(),
            },
        }
    }

    fn compile_body(&mut self, id: BodyId, plan: BodyPlan) {
        let frame = self.new_frame(id, &plan);
        self.frames.push(frame);
        self.bind_parameters(&plan.patterns, &plan.params, plan.span);
        self.move_entry_captures(plan.span);
        let result = self.temp();
        self.walk_expr(plan.body, result);
        self.abandon_unless_block(plan.body);
        self.emit(Op::Return(result), plan.span);
        self.finish_body(id, plan);
    }

    fn new_frame(&self, id: BodyId, plan: &BodyPlan) -> FrameBuilder {
        let BodyPlan {
            module,
            info_key,
            bounds_key,
            dictionaries,
            lexical_fn,
            copy_variant,
            ..
        } = *plan;
        let info = self.tables(module).bodies.get(&info_key);
        let param_bounds =
            match copy_variant.and_then(|function| self.checked.copy_bounds(function)) {
                Some(bounds) => bounds.to_vec(),
                None => self.tables(module).bodies[&bounds_key].param_bounds.clone(),
            };
        let slots = info.map_or(0, |b| b.slots);
        let slot_ownership = info
            .map(|info| {
                info.slot_tys
                    .iter()
                    .map(|ty| self.ownership_class(module, ty, &param_bounds))
                    .collect()
            })
            .unwrap_or_default();
        FrameBuilder {
            failure_metadata: FailureMetadata::default(),
            captures: self.program.bodies[id.0 as usize].captures.clone(),
            entry_captures: info
                .map(|info| info.entry_captures.clone())
                .unwrap_or_default(),
            slot_ownership,
            module,
            code: Vec::new(),
            spans: Vec::new(),
            next_temp: slots,
            max_reg: slots,
            scalar: info
                .map(|body| body.slot_tys.iter().map(is_scalar_ty).map(Some).collect())
                .unwrap_or_default(),
            scalar_types: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| match scalar_type(ty) {
                            Some(ty) => ScalarState::Exact(ty),
                            None => ScalarState::Mixed,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            current_scalar_types: info
                .map(|body| body.slot_tys.iter().map(scalar_type).collect())
                .unwrap_or_default(),
            scalar_hints: Vec::new(),
            scalar_results: Vec::new(),
            result_ownership: Vec::new(),
            ownership: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| Some(self.ownership_class(module, ty, &param_bounds)))
                        .collect()
                })
                .unwrap_or_default(),

            unwind: Vec::new(),
            span_plans: HashMap::new(),
            acquisitions: Vec::new(),
            result_contexts: HashMap::new(),
            pattern_alternatives: HashMap::new(),
            loops: Vec::new(),
            scopes: Vec::new(),
            param_bounds,
            dictionaries,
            lexical_fn,
            copy_variant,
            copy_calls: Vec::new(),
        }
    }

    fn bind_parameters(&mut self, patterns: &[PatId], params: &[ParamDecl], span: Span) {
        for (index, pattern) in patterns.iter().copied().enumerate() {
            // A `read` parameter is one plain name already in its register.
            if params
                .get(index)
                .is_some_and(|param| param.mode == ParamMode::Read)
            {
                continue;
            }
            self.bind(pattern, index as Reg, span);
        }
    }

    fn move_entry_captures(&mut self, span: Span) {
        let mut moved_in = Vec::new();
        for (capture, slot) in self.frame().entry_captures.clone() {
            let plan =
                self.intern_plan(CleanupPlan::scope(moved_in.iter().rev().cloned().collect()));
            self.emit_planned(
                Op::Load(
                    slot,
                    Operand::new(Root::Capture(capture), OperandMode::Move),
                ),
                span,
                plan,
            );
            moved_in.push(CleanupDrop::intact(slot));
        }
    }

    fn finish_body(&mut self, id: BodyId, plan: BodyPlan) {
        let BodyPlan {
            module,
            body,
            info_key,
            params,
            lexical_fn,
            copy_variant,
            result_scalar,
            closure,
            ..
        } = plan;
        let info = self.tables(module).bodies.get(&info_key);
        let slots = info.map_or(0, |b| b.slots);
        let mut cells: Vec<u32> = info
            .map(|b| b.cells.iter().copied().collect())
            .unwrap_or_default();
        cells.sort_unstable();
        let frame = self.frames.pop().expect("frame");
        let closure_site = closure.map(|expr| self.ast(module).closure_id(expr));
        let target = &mut self.program.bodies[id.0 as usize];
        target.failure_metadata = Some(frame.failure_metadata);
        target.params = params;
        target.registers = frame.max_reg.max(slots);
        target.scalar = frame
            .scalar
            .into_iter()
            .map(|scalar| scalar.unwrap_or(false))
            .collect();
        target.scalar.resize(target.registers as usize, false);
        target.scalar_types = frame
            .scalar_types
            .into_iter()
            .map(|state| match state {
                ScalarState::Exact(ty) => Some(ty),
                ScalarState::Unknown | ScalarState::Mixed => None,
            })
            .collect();
        target.scalar_types.resize(target.registers as usize, None);
        target.scalar_results = frame.scalar_results;
        target.result_scalar = result_scalar;
        target.result_ownership = frame.result_ownership;
        target.unwind = frame.unwind;
        target.reuse_capacity = frame.code.len() as u32;
        target.cells = cells;
        target.code = frame.code;
        target.spans = frame.spans;
        target.copy_calls = frame.copy_calls;
        target.retires_argument = closure.is_none()
            && lexical_fn.is_some_and(|function| {
                self.checked.world.fn_info(function).body == body
                    && self.checked.world.is_own_close(function)
            });
        if let Some(site) = closure_site {
            target.site = Some((module, site));
            if copy_variant.is_some() {
                self.program
                    .copy_closure_bodies
                    .insert((module.0, site), id);
            } else {
                self.program.closure_bodies.insert((module.0, site), id);
            }
        }
        crate::vm::memory::annotate_disposition(
            &mut self.program,
            id,
            &frame.acquisitions,
            &mut self.plans,
        );
    }
}
