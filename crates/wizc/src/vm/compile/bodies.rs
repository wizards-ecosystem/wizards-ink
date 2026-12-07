use std::collections::HashMap;

use crate::ast::{self, ExprId, ExprKind, PatId};
use crate::check::MainEntry;
use crate::check::types::{ConstId, FnId, ModuleId};
use crate::check::world::{CleanupHold, Close};
use crate::interp::RunFn;
use crate::span::Span;
use crate::vm::code::{
    Body, BodyId, CleanupPlan, FailureMetadata, Mode as OperandMode, Op, Operand, OwnershipClass,
    ParamDecl, ParamMode, Reg, Root, ScalarType,
};

use super::{At, Compiler, FrameBuilder, ScalarState, is_scalar_ty, param_mode, scalar_type};

/// `info_key` is the checker's key for the frame layout: a closure's is its expression, not its block.
struct BodyPlan {
    module: ModuleId,
    body: ExprId,
    info_key: ExprId,
    bounds_key: ExprId,
    params: Vec<ParamDecl>,
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    result_scalar: Option<ScalarType>,
    span: Span,
    closure: Option<ExprId>,
    patterns: Vec<PatId>,
}

pub(super) enum Pending {
    Fn {
        id: BodyId,
        fn_id: FnId,
    },
    /// A test, a constant, a default argument: a body with no parameters.
    Body {
        id: BodyId,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        lexical_fn: Option<FnId>,
    },
    Closure {
        id: BodyId,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
    },
}

impl Compiler<'_> {
    /// What the host enters by id: `main`, every test and every resource's `close`; with `every`,
    /// every function too.
    pub(super) fn reserve_roots(&mut self, every: bool) {
        let checked = self.checked;
        for (index, info) in checked.world.fns.iter().enumerate() {
            self.lexical_fns
                .insert((info.module, info.body), FnId(index as u32));
        }
        if every {
            for index in 0..checked.world.fns.len() {
                self.function(FnId(index as u32));
            }
        }
        if let Some(main) = checked.main_entry() {
            self.program.main = Some(MainEntry {
                function: self.function(main.function),
                ..main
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
                lexical_fn: None,
            });
        }
        let mut structs = std::mem::take(&mut self.program.world.structs);
        for info in &mut structs {
            if let Some(Close::Fn(id)) = &mut info.close {
                *id = self.function(*id);
            }
        }
        self.program.world.structs = structs;
    }

    /// The program's id for a checked function, whose body is lowered once something reaches it.
    pub(super) fn function(&mut self, checked: FnId) -> FnId {
        if let Some(&id) = self.functions.get(&checked) {
            return id;
        }
        let id = FnId(self.program.fns.len() as u32);
        self.functions.insert(checked, id);
        let info = self.checked.world.fn_info(checked);
        let body = self.reserve(info.name.clone(), info.module, info.span);
        self.program.fns.push(body);
        self.program.world.fns.push(RunFn::of(info));
        self.pending.push(Pending::Fn {
            id: body,
            fn_id: checked,
        });
        id
    }

    /// The program's id for a checked constant, likewise.
    pub(super) fn constant(&mut self, checked: ConstId) -> ConstId {
        if let Some(&id) = self.constants.get(&checked) {
            return id;
        }
        let id = ConstId(self.program.consts.len() as u32);
        self.constants.insert(checked, id);
        let info = &self.checked.world.consts[checked.0 as usize];
        let body = self.reserve(info.name.clone(), info.module, info.span);
        self.program.consts.push(body);
        self.pending.push(Pending::Body {
            id: body,
            module: info.module,
            body: info.value,
            bounds_key: info.value,
            lexical_fn: None,
        });
        id
    }

    pub(super) fn compile_pending_bodies(&mut self) {
        while let Some(job) = self.pending.pop() {
            self.compile_pending(&job);
        }
    }

    /// The body for a closure expression, compiled once and shared.
    pub(super) fn closure_body(&mut self, module: ModuleId, expr: ExprId) -> BodyId {
        let key = (module.0, expr.0);
        if let Some(id) = self.closures.get(&key) {
            return *id;
        }
        let ExprKind::Closure { params, body, .. } = &self.ast(module).expr(expr).kind else {
            unreachable!("closure body of a non-closure")
        };
        let (params, body) = (params.len() as u32, *body);
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("fn(..)".to_string(), module, span);
        self.closures.insert(key, id);
        let lexical_fn = self.frame_mut().lexical_fn;
        self.pending.push(Pending::Closure {
            id,
            module,
            expr,
            body,
            params,
            lexical_fn,
        });
        id
    }

    /// A default argument runs in its callee's module and frame.
    pub(super) fn default_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        bounds_key: ExprId,
    ) -> BodyId {
        let key = (module.0, expr.0);
        if let Some(id) = self.defaults.get(&key) {
            return *id;
        }
        let span = self.ast(module).expr(expr).span;
        let id = self.reserve("default".to_string(), module, span);
        self.defaults.insert(key, id);
        let lexical_fn = self.lexical_fns.get(&(module, bounds_key)).copied();
        self.pending.push(Pending::Body {
            id,
            module,
            body: expr,
            bounds_key,
            lexical_fn,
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
            persistent: 0,
            scalar: Vec::new(),
            scalar_types: Vec::new(),
            scalar_results: Vec::new(),
            block_fields: Vec::new(),
            result_scalar: None,
            result_ownership: Vec::new(),
            unwind: Vec::new(),
            reuse_capacity: 0,
            cells: Vec::new(),
            code: Vec::new(),
            spans: Vec::new(),
            retires_argument: false,
            shadows: Vec::new(),
            shadow_start: 0,
            shadow_end: 0,
            shadow_cleanups: Vec::new(),
            holds_copies: false,
            holds_channels: false,
        });
        BodyId(self.program.bodies.len() as u32 - 1)
    }

    fn compile_pending(&mut self, job: &Pending) {
        let (id, plan) = match *job {
            Pending::Fn { id, fn_id } => (id, self.function_plan(fn_id)),
            Pending::Body {
                id,
                module,
                body,
                bounds_key,
                lexical_fn,
            } => (id, self.body_plan(module, body, bounds_key, lexical_fn)),
            Pending::Closure {
                id,
                module,
                expr,
                body,
                params,
                lexical_fn,
            } => (
                id,
                self.closure_plan(module, expr, body, params, lexical_fn),
            ),
        };
        self.compile_body(id, plan);
    }

    fn function_plan(&self, fn_id: FnId) -> BodyPlan {
        let info = self.checked.world.fn_info(fn_id);
        let (module, body, span) = (info.module, info.body, info.span);
        let params = info.params.len() as u32;
        let result_scalar = scalar_type(&info.return_type);
        let bounds = &info.bounds;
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
        lexical_fn: Option<FnId>,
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
            params: Vec::new(),
            dictionaries: None,
            lexical_fn,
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
                        &self.tables(module).bodies[&expr].param_bounds,
                    ),
                })
                .collect(),
            dictionaries: None,
            lexical_fn,
            result_scalar,
            span,
            closure: Some(expr),
            patterns: match &self.ast(module).expr(expr).kind {
                ast::ExprKind::Closure { params, .. } => {
                    params.iter().map(|param| param.pat).collect()
                }
                _ => Vec::new(),
            },
        }
    }

    fn compile_body(&mut self, id: BodyId, plan: BodyPlan) {
        let frame = self.new_frame(id, &plan);
        self.frames.push(frame);
        let at = At::position(plan.span);
        self.bind_parameters(&plan.patterns, &plan.params, at);
        self.move_entry_captures(at);
        let result = self.temp();
        self.walk_expr(plan.body, result);
        self.abandon_unless_block(plan.body);
        self.emit(Op::Return(result), at);
        self.finish_body(id, plan);
    }

    /// Each copyable slot that may reach a channel is kept to its block's end: a slot whose type
    /// holds a channel, a by-value parameter and a shared cell, none of which is released early,
    /// by its own register; another whose type is a function or a type parameter by a shadow that
    /// keeps the value only when it reaches a channel at run time ([ADR-0209]). A `read` or
    /// `inout` parameter is the caller's, though one whose type holds a channel still keeps its
    /// body off the native tier.
    fn copy_holds(
        &self,
        module: ModuleId,
        info: Option<&crate::check::BodyInfo>,
        bounds: &[crate::check::traits::TraitSet],
        (slots, params): (u32, &[ParamDecl]),
    ) -> (Vec<Option<Reg>>, bool, bool) {
        let Some(info) = info else {
            return (Vec::new(), false, false);
        };
        let mut shadows = vec![None; slots as usize];
        let mut holds = false;
        let mut channels = false;
        let mut next = slots;
        for (slot, ty) in info.slot_tys.iter().enumerate().take(slots as usize) {
            let param = params.get(slot).map(|param| param.mode);
            let lent = matches!(param, Some(ParamMode::Read | ParamMode::Inout));
            if self.ownership_class(module, ty, bounds) != OwnershipClass::Counted {
                continue;
            }
            match self.checked.world.cleanup_hold(ty) {
                CleanupHold::None => {}
                CleanupHold::Lexical if lent => channels = true,
                _ if lent => {}
                CleanupHold::Tested if param.is_some() || info.cells.contains(&(slot as u32)) => {
                    holds = true;
                }
                CleanupHold::Lexical => {
                    holds = true;
                    channels = true;
                }
                CleanupHold::Tested => {
                    holds = true;
                    shadows[slot] = Some(next);
                    next += 1;
                }
            }
        }
        (shadows, holds, channels)
    }

    fn new_frame(&self, id: BodyId, plan: &BodyPlan) -> FrameBuilder {
        let BodyPlan {
            module,
            info_key,
            bounds_key,
            dictionaries,
            lexical_fn,
            ..
        } = *plan;
        let info = self.tables(module).bodies.get(&info_key);
        let param_bounds = self.tables(module).bodies[&bounds_key].param_bounds.clone();
        let slots = info.map_or(0, |info| info.slots);
        let (shadows, holds_copies, holds_channels) =
            self.copy_holds(module, info, &param_bounds, (slots, &plan.params));
        let shadow_count = shadows.iter().flatten().count() as u32;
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
            body: info_key,
            code: Vec::new(),
            spans: Vec::new(),
            next_temp: slots + shadow_count,
            max_reg: slots + shadow_count,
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
            block_fields: Vec::new(),
            ownership: info
                .map(|body| {
                    body.slot_tys
                        .iter()
                        .map(|ty| Some(self.ownership_class(module, ty, &param_bounds)))
                        .collect()
                })
                .unwrap_or_default(),
            unwind: Vec::new(),
            site_plans: HashMap::new(),
            acquisitions: Vec::new(),
            result_contexts: HashMap::new(),
            held_results: HashMap::new(),
            held_temps: Vec::new(),
            closed_places: Vec::new(),
            channel_places: Vec::new(),
            pattern_alternatives: HashMap::new(),
            loops: Vec::new(),
            scopes: Vec::new(),
            shadows,
            holds_copies,
            holds_channels,
            param_bounds,
            dictionaries,
            lexical_fn,
        }
    }

    fn bind_parameters(&mut self, patterns: &[PatId], params: &[ParamDecl], at: At) {
        for (index, pattern) in patterns.iter().copied().enumerate() {
            // A `read` parameter is one plain name already in its register.
            if params
                .get(index)
                .is_some_and(|param| param.mode == ParamMode::Read)
            {
                continue;
            }
            self.bind(pattern, index as Reg, at);
        }
    }

    fn move_entry_captures(&mut self, at: At) {
        let mut moved_in = Vec::new();
        for (capture, slot) in self.frame_mut().entry_captures.clone() {
            let plan =
                self.intern_plan(CleanupPlan::scope(moved_in.iter().rev().cloned().collect()));
            self.emit_planned(
                Op::Load(
                    slot,
                    Operand::new(Root::Capture(capture), OperandMode::Move),
                ),
                at,
                plan,
            );
            moved_in.push(self.owner(slot));
        }
    }

    fn finish_body(&mut self, id: BodyId, plan: BodyPlan) {
        let BodyPlan {
            module,
            body,
            info_key,
            params,
            lexical_fn,
            result_scalar,
            closure,
            ..
        } = plan;
        let info = self.tables(module).bodies.get(&info_key);
        let slots = info.map_or(0, |info| info.slots);
        let mut cells: Vec<u32> = info
            .map(|info| info.cells.iter().copied().collect())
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
        target.block_fields = frame.block_fields;
        target.unwind = frame.unwind;
        target.reuse_capacity = frame.code.len() as u32;
        target.cells = cells;
        target.code = frame.code;
        target.spans = frame.spans;
        target.holds_copies = frame.holds_copies;
        target.holds_channels = frame.holds_channels;
        if frame.shadows.iter().any(Option::is_some) {
            target.shadows = vec![Reg::MAX; target.registers as usize];
            for (slot, shadow) in frame.shadows.iter().enumerate() {
                if let Some(shadow) = shadow {
                    target.shadows[slot] = *shadow;
                }
            }
        }
        target.shadow_start = slots;
        target.shadow_end = slots + frame.shadows.iter().flatten().count() as u32;
        target.retires_argument = closure.is_none()
            && lexical_fn.is_some_and(|function| {
                self.checked.world.fn_info(function).body == body
                    && self.checked.world.is_own_close(function)
            });
        if let Some(site) = closure_site {
            target.site = Some((module, site));
            self.program.closure_bodies.insert((module.0, site), id);
        }
        crate::vm::memory::strengthen_inout_seating(
            &mut self.program,
            id,
            (&frame.closed_places, &frame.channel_places),
        );
        crate::vm::memory::annotate_disposition(
            &mut self.program,
            id,
            &frame.acquisitions,
            &frame.held_temps,
            &frame.slot_ownership,
            &mut self.plans,
        );
        let body = &self.program.bodies[id.0 as usize];
        if !body.shadows.is_empty() {
            let mut plans: Vec<u32> = body
                .code
                .iter()
                .filter_map(|op| match op {
                    Op::Cleanup(_, plan) => Some(*plan),
                    _ => None,
                })
                .filter(|&plan| {
                    let plan = &self.program.cleanups[plan as usize];
                    plan.retiring.is_none()
                        && plan.vacancies.is_empty()
                        && plan.entries.iter().all(|drop| body.is_shadow(drop.slot))
                })
                .collect();
            plans.sort_unstable();
            plans.dedup();
            self.program.bodies[id.0 as usize].shadow_cleanups = plans;
        }
    }
}
