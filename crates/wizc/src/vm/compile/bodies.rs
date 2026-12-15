use std::collections::HashMap;

use crate::ast::{self, ExprKind};
use crate::check::world::CleanupHold;
use crate::interp::run_fn;
use wizir::code::{
    Body, BodyId, CleanupPlan, FailureMetadata, Mode as OperandMode, Op, Operand, OwnershipClass,
    ParamDecl, ParamMode, Reg, Root, Shape, Type, TypeId, Typing,
};
use wizir::ids::Close;
use wizir::ids::MainEntry;
use wizir::ids::{ConstId, FnId, ModuleId};
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

use super::instances::Instancing;
use super::{At, Compiler, FrameBuilder, param_mode};
use crate::mono::Unit;

/// `info_key` is the checker's key for the frame layout: a closure's is its expression, not its block.
struct BodyPlan {
    module: ModuleId,
    body: ExprId,
    info_key: ExprId,
    bounds_key: ExprId,
    params: Vec<ParamDecl>,
    /// The type of each parameter's value.
    param_types: Vec<TypeId>,
    dictionaries: Option<u32>,
    lexical_fn: Option<FnId>,
    result: TypeId,
    span: Span,
    closure: Option<ExprId>,
    /// Which of its site's closure bodies it is.
    site_instance: u32,
    patterns: Vec<PatId>,
}

pub(super) enum Pending {
    Fn {
        id: BodyId,
        fn_id: FnId,
        instancing: Instancing,
    },
    /// A test, a constant, a default argument: a body with no parameters.
    Body {
        id: BodyId,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        lexical_fn: Option<FnId>,
        instancing: Instancing,
    },
    Closure {
        id: BodyId,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
        instancing: Instancing,
        site_instance: u32,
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
            let discovered = self.mono.as_ref().and_then(|mono| mono.discovery.main);
            let function = match discovered {
                Some(instance) => self.instance_function(instance),
                None => self.function(main.function),
            };
            self.program.main = Some(MainEntry { function, ..main });
        }
        for index in 0..checked.world.tests.len() {
            let info = &checked.world.tests[index];
            let id = self.reserve(info.name.clone(), info.module, info.span);
            self.program.tests.push(id);
            self.pending.push(Pending::Body {
                id,
                module: info.module,
                body: info.body,
                bounds_key: info.body,
                lexical_fn: None,
                instancing: Instancing {
                    unit: self.mono.as_ref().map(|_| Unit::Test(index as u32)),
                    theta: None,
                },
            });
        }
        let mut structs = std::mem::take(&mut self.program.world.structs);
        for info in &mut structs {
            if let Some(Close::Fn(id)) = &mut info.close {
                *id = self.close_function(*id);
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
        self.program.world.fns.push(run_fn(info));
        self.pending.push(Pending::Fn {
            id: body,
            fn_id: checked,
            instancing: Instancing::default(),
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
            instancing: Instancing {
                unit: self.mono.as_ref().map(|_| Unit::Const(checked)),
                theta: None,
            },
        });
        id
    }

    pub(super) fn compile_pending_bodies(&mut self) {
        while let Some(job) = self.pending.pop() {
            self.compile_pending(job);
        }
    }

    /// The body for a closure expression, compiled once and shared.
    pub(super) fn closure_body(&mut self, module: ModuleId, expr: ExprId) -> BodyId {
        let key = (module.0, expr.0, self.instancing.unit);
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
        let site = self.ast(module).closure_id(expr);
        let count = self.closure_instances.entry((module.0, site)).or_insert(0);
        let site_instance = *count;
        *count += 1;
        self.pending.push(Pending::Closure {
            id,
            module,
            expr,
            body,
            params,
            lexical_fn,
            instancing: self.instancing.clone(),
            site_instance,
        });
        id
    }

    /// A default argument runs in its callee's module and frame.
    pub(super) fn default_body(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        bounds_key: ExprId,
        instancing: Instancing,
    ) -> BodyId {
        let key = (module.0, expr.0, instancing.unit);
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
            instancing,
        });
        id
    }

    pub(super) fn reserve(&mut self, name: String, module: ModuleId, span: Span) -> BodyId {
        self.movable_inouts.push(Vec::new());
        self.program.bodies.push(Body {
            failure_metadata: None,
            name,
            module,
            span,
            site: None,
            generics: 0,
            params: Vec::new(),
            captures: Vec::new(),
            registers: 0,
            persistent: 0,
            entry: Vec::new(),
            result: self.program.types.never(),
            result_ownership: Vec::new(),
            unwind: Vec::new(),
            reuse_capacity: 0,
            cells: Vec::new(),
            cell_types: Vec::new(),
            code: Vec::new(),
            spans: Vec::new(),
            annotations: Vec::new(),
            frames: Vec::new(),
            typing: Typing::default(),
            retires_argument: false,
            shadows: Vec::new(),
            shadow_start: 0,
            shadow_end: 0,
            shadow_cleanups: Vec::new(),
            holds_channels: false,
        });
        BodyId(self.program.bodies.len() as u32 - 1)
    }

    fn compile_pending(&mut self, job: Pending) {
        let (id, plan) = match job {
            Pending::Fn {
                id,
                fn_id,
                instancing,
            } => {
                self.instancing = instancing;
                (id, self.function_plan(fn_id))
            }
            Pending::Body {
                id,
                module,
                body,
                bounds_key,
                lexical_fn,
                instancing,
            } => {
                self.instancing = instancing;
                (id, self.body_plan(module, body, bounds_key, lexical_fn))
            }
            Pending::Closure {
                id,
                module,
                expr,
                body,
                params,
                lexical_fn,
                instancing,
                site_instance,
            } => {
                self.instancing = instancing;
                let mut plan = self.closure_plan(module, expr, body, params, lexical_fn);
                plan.site_instance = site_instance;
                (id, plan)
            }
        };
        self.compile_body(id, plan);
        self.instancing = Instancing::default();
    }

    fn function_plan(&mut self, fn_id: FnId) -> BodyPlan {
        let info = self.checked.world.fn_info(fn_id);
        let (module, body, span) = (info.module, info.body, info.span);
        let params = info.params.len() as u32;
        let bounds = &info.bounds;
        // An instance meets its bounds by its types and takes no dictionaries.
        let dictionaries = if self.instancing.theta.is_none() {
            info.witnesses.len()
        } else {
            0
        };
        let mut param_types: Vec<TypeId> = info
            .params
            .iter()
            .map(|param| self.type_of(&param.ty))
            .collect();
        if dictionaries > 0 {
            param_types.extend(self.dictionary_types(fn_id));
        }
        let result = self.type_of(&info.return_type);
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
                .chain(std::iter::repeat_n(
                    ParamDecl {
                        mode: ParamMode::ByValue,
                        ownership: OwnershipClass::Counted,
                    },
                    dictionaries,
                ))
                .collect(),
            param_types,
            dictionaries: Some(params),
            lexical_fn: Some(fn_id),
            result,
            span,
            closure: None,
            site_instance: 0,
            patterns: info.params.iter().map(|param| param.pattern).collect(),
        }
    }

    fn body_plan(
        &mut self,
        module: ModuleId,
        body: ExprId,
        bounds_key: ExprId,
        lexical_fn: Option<FnId>,
    ) -> BodyPlan {
        let span = self.ast(module).expr(body).span;
        let result = self.expr_type(module, body);
        BodyPlan {
            module,
            body,
            info_key: body,
            bounds_key,
            params: Vec::new(),
            param_types: Vec::new(),
            dictionaries: None,
            lexical_fn,
            result,
            span,
            closure: None,
            site_instance: 0,
            patterns: Vec::new(),
        }
    }

    fn closure_plan(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        body: ExprId,
        params: u32,
        lexical_fn: Option<FnId>,
    ) -> BodyPlan {
        let span = self.ast(module).expr(expr).span;
        let slot_tys = &self.tables(module).bodies[&expr].slot_tys;
        let param_types = slot_tys
            .iter()
            .take(params as usize)
            .map(|ty| self.type_of(ty))
            .collect();
        let signature = self.expr_type(module, expr);
        let Shape::Callable(_, result) = self.program.types.shape(signature) else {
            unreachable!("the checker types a closure as a callable")
        };
        let result = *result;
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
            param_types,
            dictionaries: None,
            lexical_fn,
            result,
            span,
            closure: Some(expr),
            site_instance: 0,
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
    /// `inout` parameter is the caller's. Only a counted input free of channels both before
    /// and after substitution may be moved before a proven replacement.
    fn copy_holds(
        &self,
        module: ModuleId,
        info: Option<&crate::check::BodyInfo>,
        bounds: &[crate::check::traits::TraitSet],
        (slots, params): (u32, &[ParamDecl]),
    ) -> (Vec<Option<Reg>>, bool, Vec<Reg>) {
        let Some(info) = info else {
            return (Vec::new(), false, Vec::new());
        };
        let mut shadows = vec![None; slots as usize];
        let mut channels = false;
        let mut movable_inouts = Vec::new();
        let mut next = slots;
        for (slot, ty) in info.slot_tys.iter().enumerate().take(slots as usize) {
            if self.ownership_class(module, ty, bounds) != OwnershipClass::Counted {
                continue;
            }
            // The checker's plans name a generically tested copy from its declaration on, which
            // only a shadow, filled when it is written, can own.
            let declared = self.checked.world.cleanup_hold(ty);
            let closed = self.checked.world.cleanup_hold(&self.close(ty));
            if params
                .get(slot)
                .is_some_and(|param| param.mode == ParamMode::Inout)
                && declared == CleanupHold::None
                && closed == CleanupHold::None
            {
                movable_inouts.push(slot as Reg);
            }
            let hold = match (declared, closed) {
                (CleanupHold::Tested, CleanupHold::Lexical) => CleanupHold::Tested,
                (_, closed) => closed,
            };
            match hold {
                CleanupHold::Lexical => channels = true,
                CleanupHold::Tested
                    if slot >= params.len() && !info.cells.contains(&(slot as u32)) =>
                {
                    shadows[slot] = Some(next);
                    next += 1;
                }
                CleanupHold::None | CleanupHold::Tested => {}
            }
        }
        (shadows, channels, movable_inouts)
    }

    fn new_frame(&mut self, id: BodyId, plan: &BodyPlan) -> FrameBuilder {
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
        let (shadows, holds_channels, movable_inouts) =
            self.copy_holds(module, info, &param_bounds, (slots, &plan.params));
        self.movable_inouts[id.0 as usize] = movable_inouts;
        let shadow_count = shadows.iter().flatten().count() as u32;
        let slot_ownership = info
            .map(|info| {
                info.slot_tys
                    .iter()
                    .map(|ty| self.ownership_class(module, ty, &param_bounds))
                    .collect()
            })
            .unwrap_or_default();
        let mut slot_types: Vec<TypeId> = info
            .map(|info| info.slot_tys.iter().map(|ty| self.type_of(ty)).collect())
            .unwrap_or_default();
        let erased = self.instancing.theta.is_none();
        if let (Some(first), Some(function), None, true) =
            (dictionaries, lexical_fn, plan.closure, erased)
        {
            for (slot, ty) in (first as usize..).zip(self.dictionary_types(function)) {
                if let Some(held) = slot_types.get_mut(slot) {
                    *held = ty;
                }
            }
        }
        FrameBuilder {
            failure_metadata: FailureMetadata::default(),
            captures: self.program.bodies[id.0 as usize].captures.clone(),
            entry_captures: info
                .map(|info| info.entry_captures.clone())
                .unwrap_or_default(),
            slot_ownership,
            slot_types,
            result_type: plan.result,

            module,
            body: info_key,
            code: Vec::new(),
            spans: Vec::new(),
            next_temp: slots + shadow_count,
            max_reg: slots + shadow_count,
            current_scalar_types: info
                .map(|body| body.slot_tys.iter().map(|ty| self.scalar_of(ty)).collect())
                .unwrap_or_default(),
            scalar_hints: Vec::new(),
            boxed_hints: Vec::new(),
            annotations: Vec::new(),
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
            site_plans: HashMap::new(),
            acquisitions: Vec::new(),
            acquired: HashMap::new(),
            first_writes: HashMap::new(),
            result_contexts: HashMap::new(),
            held_results: HashMap::new(),
            held_temps: Vec::new(),
            evaluated: Vec::new(),
            closed_places: Vec::new(),
            channel_places: Vec::new(),
            pattern_alternatives: HashMap::new(),
            guard_cells: Vec::new(),
            loops: Vec::new(),
            scopes: Vec::new(),
            shadows,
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
            let span = self.ast(self.module()).pat(pattern).span;
            self.bind(pattern, index as Reg, At { span, ..at });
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
                    Operand::new(
                        Root::Capture(capture - self.dictionary_captures()),
                        OperandMode::Move,
                    ),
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
            param_types,
            lexical_fn,
            result,
            closure,
            site_instance,
            ..
        } = plan;
        let info = self.tables(module).bodies.get(&info_key);
        let slots = info.map_or(0, |info| info.slots);
        // An instance's dictionary slots, after its parameters, are never written.
        let dictionary_slots = match lexical_fn {
            Some(function) if closure.is_none() && self.instancing.theta.is_some() => {
                let info = self.checked.world.fn_info(function);
                let first = info.params.len() as u32;
                first..first + info.witnesses.len() as u32
            }
            _ => 0..0,
        };
        let mut cells: Vec<u32> = info
            .map(|info| {
                info.cells
                    .iter()
                    .copied()
                    .filter(|slot| !dictionary_slots.contains(slot))
                    .collect()
            })
            .unwrap_or_default();
        cells.sort_unstable();
        let frame = self.frames.pop().expect("frame");
        let closure_site = closure.map(|expr| self.ast(module).closure_id(expr));
        let generics = self.scope_generics(lexical_fn);
        let cell_types = cells
            .iter()
            .map(|&slot| frame.slot_types[slot as usize])
            .collect();
        let target = &mut self.program.bodies[id.0 as usize];
        target.generics = generics;
        target.cell_types = cell_types;
        target.failure_metadata = Some(frame.failure_metadata);
        target.registers = frame.max_reg.max(slots);
        target.entry = params
            .iter()
            .zip(param_types)
            .map(|(param, ty)| match param.mode {
                ParamMode::Read => Type::Lent(ty),
                ParamMode::ByValue | ParamMode::Inout => Type::Owned(ty),
            })
            .collect();
        target.result = result;
        target.result_ownership = frame.result_ownership;
        target.unwind = frame.unwind;
        target.reuse_capacity = frame.code.len() as u32;
        target.cells = cells;
        target.code = frame.code;
        target.spans = frame.spans;
        target.annotations = frame.annotations;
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
        target.params = params;
        target.retires_argument = closure.is_none()
            && lexical_fn.is_some_and(|function| {
                self.checked.world.fn_info(function).body == body
                    && self.checked.world.is_own_close(function)
            });
        if let Some(site) = closure_site {
            target.site = Some((module, site, site_instance));
            self.program
                .closure_bodies
                .insert((module.0, site, site_instance), id);
        }
        wizir::memory::strengthen_inout_seating(
            &mut self.program,
            id,
            (&frame.closed_places, &frame.channel_places),
        );
        wizir::memory::annotate_disposition(
            &mut self.program,
            id,
            &frame.acquisitions,
            &frame.held_temps,
            &frame.slot_ownership,
            &mut self.plans,
        );
        self.note_shadow_cleanups(id);
    }

    /// How many type parameters the body being lowered may name: none in an instance, its lexical
    /// function's in erased code.
    fn scope_generics(&self, lexical_fn: Option<FnId>) -> u32 {
        match (&self.instancing.theta, lexical_fn) {
            (None, Some(function)) => self.checked.world.fn_info(function).generics,
            _ => 0,
        }
    }

    /// The dictionary each bound of a function takes, over its type parameters.
    pub(super) fn dictionary_types(&mut self, function: FnId) -> Vec<TypeId> {
        let checked = self.checked;
        checked
            .world
            .fn_info(function)
            .witnesses
            .iter()
            .map(|witness| {
                let (interface, args) = super::witness_type(&mut self.program.types, witness);
                self.program
                    .types
                    .intern(wizir::code::Shape::Dict(interface, args))
            })
            .collect()
    }

    /// The cleanup plans whose every owner is a shadow, which have nothing to do while none is filled.
    fn note_shadow_cleanups(&mut self, id: BodyId) {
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
