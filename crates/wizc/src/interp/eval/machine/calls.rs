use super::{
    Abandon, Action, AfterCleanup, CallBoundary, Cont, Machine, OwnedDrop, ResolvedCall, Resume,
    ValueCall,
};
use crate::ast::{self, ExprId};
use crate::check::types::{FnId, ModuleId};
use crate::check::{ArgSource, CallTarget};
use crate::execution::{CallOwnership, CallableIdentity, FailureSite, TaskKey};
use crate::interp::eval::{BuiltinId, ConformanceId, Evidence, InoutMode, Place, Signal};
use crate::interp::value::{ClosureValue, Heap, Value, cleanup_plan, cleanup_values};
use crate::interp::{CallAdmission, Panic, StackEntry};
use crate::span::Span;

impl Machine<'_, '_> {
    fn builtin_retain(&self, id: BuiltinId, expr: ExprId) -> crate::interp::builtins::RetainMask {
        let sig = self.interp.world().builtin(id);
        let copy = self
            .frame()
            .copy_variant
            .and_then(|function| self.interp.checked.copy_bounds(function));
        let bounds = copy.unwrap_or_else(|| {
            self.frame().bounds_key.map_or(&[][..], |key| {
                self.interp.tables(self.module()).bodies[&key]
                    .param_bounds
                    .as_slice()
            })
        });
        let actual = self
            .interp
            .tables(self.module())
            .call_type_args
            .get(&expr)
            .cloned()
            .unwrap_or_default();
        let mut retain = crate::interp::builtins::RetainMask::default();
        for (index, ty) in sig.params.iter().enumerate() {
            let kept = (index == 0 && sig.first_inout)
                || !(index == 0 && sig.first_read)
                    && self
                        .interp
                        .world()
                        .holds_resource_with_bounds(&ty.instantiate(&actual), bounds);
            retain.push(kept);
        }
        retain
    }

    /// Whether a call borrows the linear argument it gives `param`, so the
    /// caller keeps it.
    fn borrows_arg(&self, state: &ResolvedCall, param: usize, arg: ExprId) -> bool {
        self.interp.world().param_is_read(&state.res.target, param)
            && self.ownership().linear_expr(arg)
    }

    /// A binding or a field path through one: the linear places the ownership
    /// checker tracks, which a `read` parameter borrows where they stand.
    fn read_place_expr(&self, mut expr: ExprId) -> bool {
        let module = self.module();
        loop {
            match &self.interp.ast(module).expr(expr).kind {
                ast::ExprKind::Field {
                    base,
                    optional: false,
                    ..
                } if !self.interp.tables(module).name_res.contains_key(&expr) => expr = *base,
                ast::ExprKind::Name(_) | ast::ExprKind::Field { .. } => {
                    return matches!(
                        self.interp.tables(module).name_res.get(&expr),
                        Some(crate::check::NameRes::Local(_) | crate::check::NameRes::Capture(_))
                    );
                }
                _ => return false,
            }
        }
    }

    fn param_of(&self, state: &ResolvedCall, wanted: ArgSource) -> Option<usize> {
        state.res.args.iter().position(|source| *source == wanted)
    }

    pub(super) fn start_resolved(&mut self, state: ResolvedCall) -> Action {
        let takes_receiver = state
            .res
            .args
            .iter()
            .any(|source| matches!(source, ArgSource::Receiver));
        let Some(receiver) = state.receiver.filter(|_| takes_receiver) else {
            return self.next_arg(state);
        };
        let first_inout = match state.res.target {
            CallTarget::Fn(id) => self
                .interp
                .world()
                .fn_info(id)
                .params
                .first()
                .is_some_and(|param| param.inout),
            CallTarget::Builtin(id) => self.interp.world().builtin(id).first_inout,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.interp.world().interface_info(interface).requirements[requirement as usize]
                .params
                .first()
                .is_some_and(|param| param.inout),
            _ => false,
        };
        let borrowed = self
            .param_of(&state, ArgSource::Receiver)
            .is_some_and(|param| self.borrows_arg(&state, param, receiver));
        if first_inout {
            self.conts.push(Cont::ReceiverPlace(state));
            Action::EvalPlace(receiver)
        } else if borrowed && self.read_place_expr(receiver) {
            self.conts.push(Cont::ReceiverRead(state));
            Action::EvalPlace(receiver)
        } else {
            self.conts.push(Cont::ReceiverValue(state));
            Action::Eval(receiver)
        }
    }

    pub(super) fn next_arg(&mut self, mut state: ResolvedCall) -> Action {
        if state.next_arg == state.args.len() {
            return self.next_param(state);
        }
        let next = state.next_arg;
        state.next_arg += 1;
        let arg = &state.args[next];
        let borrowed = self
            .param_of(&state, ArgSource::Given(next as u32))
            .is_some_and(|param| self.borrows_arg(&state, param, arg.value));
        if arg.is_ref {
            let expr = arg.value;
            self.conts.push(Cont::ArgPlace(state));
            Action::EvalPlace(expr)
        } else if borrowed && self.read_place_expr(arg.value) {
            let expr = arg.value;
            self.conts.push(Cont::ArgRead(state));
            Action::EvalPlace(expr)
        } else {
            let expr = arg.value;
            self.conts.push(Cont::ArgValue(state));
            Action::Eval(expr)
        }
    }

    pub(super) fn next_param(&mut self, mut state: ResolvedCall) -> Action {
        loop {
            if state.next_param == state.res.args.len() {
                assert_eq!(
                    state.res.inout_sources.len(),
                    state.writebacks.len(),
                    "checked inout source facts match resolved destinations"
                );
                for (source, (param, _)) in state.res.inout_sources.iter().zip(&state.writebacks) {
                    assert_eq!(
                        source.param as usize, *param,
                        "checked inout source facts follow resolved parameter order"
                    );
                }
                for (_, place) in &state.writebacks {
                    if let Err(signal) = self.interp.with_place(self.frame(), place, |_| ()) {
                        let module = self.module();
                        let drops = self
                            .ownership()
                            .pre_call_drops(state.expr)
                            .expect("checked call has a pending caller plan")
                            .iter()
                            .cloned()
                            .map(OwnedDrop::from)
                            .collect();
                        self.frames.last_mut().expect("caller frame").entry_drops = Some(drops);
                        let defaults = state
                            .params
                            .iter_mut()
                            .zip(&state.res.args)
                            .filter(|(_, source)| matches!(source, ArgSource::Default(_)))
                            .map(|(value, _)| std::mem::replace(value, Value::unit()))
                            .collect();
                        return self.start_owned_values(
                            defaults,
                            module,
                            state.span,
                            AfterCleanup::Signal(*signal),
                        );
                    }
                }
                for (source, (param, place)) in
                    state.res.inout_sources.iter().zip(&state.writebacks)
                {
                    let value = match source.mode {
                        InoutMode::Copy
                            if !self.interp.can_move_copy_inout(
                                self.frame(),
                                state.expr,
                                place,
                            ) =>
                        {
                            self.read_place(place)
                        }
                        InoutMode::Copy | InoutMode::Move => self.take_place(place),
                    };
                    match value {
                        Ok(value) => state.params[*param] = value,
                        Err(_) => {
                            unreachable!("validated exclusive places cannot change during seating")
                        }
                    }
                }
                if state.optional {
                    self.conts.push(Cont::Wrap {
                        module: self.module(),
                        expr: state.expr,
                    });
                }
                return self.dispatch_resolved(state);
            }
            let param = state.next_param;
            let source = state.res.args[param];
            state.next_param += 1;
            match source {
                ArgSource::Receiver => match state.receiver_place.take() {
                    Some(place) => {
                        state.writebacks.push((param, place));
                        state.params.push(Value::unit());
                    }
                    None => state
                        .params
                        .push(state.receiver_value.take().expect("receiver evaluated")),
                },
                ArgSource::Given(0) if matches!(state.res.target, CallTarget::StructUpdate(_)) => {
                    state.params.push(Value::unit());
                }
                ArgSource::Given(index) => {
                    let index = index as usize;
                    match state.given_places[index].take() {
                        Some(place) => {
                            state.writebacks.push((param, place));
                            state.params.push(Value::unit());
                        }
                        None => state.params.push(
                            state.given_values[index]
                                .take()
                                .expect("argument evaluated"),
                        ),
                    }
                }
                ArgSource::Default(default) => {
                    let CallTarget::Fn(id) = state.res.target else {
                        unreachable!("only named functions have default parameters")
                    };
                    let copy = self.interp.checked.copy_call(
                        self.module(),
                        state.expr,
                        self.frame().copy_variant.is_some(),
                    );
                    let module = self.interp.world().fn_info(id).module;
                    let mut frame = self.interp.new_frame(module, default);
                    frame.copy_variant = copy.then_some(id);
                    self.frames.push(frame);
                    self.conts.push(Cont::DefaultFrame(state));
                    return Action::Eval(default);
                }
            }
        }
    }

    pub(super) fn dispatch_resolved(&mut self, state: ResolvedCall) -> Action {
        let module = self.module();
        if state.receiver_evaluated
            && let Some(receiver) = state.receiver
            && !self
                .param_of(&state, ArgSource::Receiver)
                .is_some_and(|param| self.borrows_arg(&state, param, receiver))
        {
            self.forget_expr(receiver);
        }
        for (index, arg) in state.args.iter().enumerate() {
            let borrowed = self
                .param_of(&state, ArgSource::Given(index as u32))
                .is_some_and(|param| self.borrows_arg(&state, param, arg.value));
            if !arg.is_ref && !borrowed {
                self.forget_expr(arg.value);
            }
        }
        let read_defaults = state
            .params
            .iter()
            .zip(&state.res.args)
            .enumerate()
            .filter(|(param, (_, source))| {
                matches!(source, ArgSource::Default(_))
                    && self.interp.world().param_is_read(&state.res.target, *param)
            })
            .map(|(_, (value, _))| value.clone())
            .collect::<Vec<_>>();
        if !read_defaults.is_empty() {
            self.conts
                .push(Cont::ReadDefaults(read_defaults, module, state.span));
        }
        match state.res.target {
            CallTarget::Fn(id) => {
                let mut params = state.params;
                if let Some(steps) = self.interp.tables(module).dictionaries.get(&state.expr) {
                    params.extend(self.dictionaries(steps));
                }
                let copy = self.interp.checked.copy_call(
                    module,
                    state.expr,
                    self.frame().copy_variant.is_some(),
                );
                self.enter_named(
                    id,
                    params,
                    (state.writebacks, Some(state.expr)),
                    module,
                    state.span,
                    CallAdmission::Guest,
                    copy,
                )
            }
            CallTarget::Builtin(id) => {
                let kind = self.interp.world().builtin(id).kind;
                let retain = self.builtin_retain(id, state.expr);
                match self.interp.run_builtin(
                    kind,
                    state.params,
                    retain.as_slice(),
                    module,
                    state.span,
                ) {
                    Ok(mut success) => {
                        if let Some(value) = success.writeback {
                            let (param, place) =
                                state.writebacks.first().expect("inout builtin has a place");
                            if let Err((signal, value)) = self.write_place(place, value) {
                                success.owned.push(crate::interp::builtins::OwnedValue {
                                    param: *param,
                                    value,
                                });
                                success.owned.sort_by_key(|owned| owned.param);
                                self.delivery_drops(state.expr, 0);
                                return self.start_failed_values(
                                    success.owned.into_iter().map(|owned| owned.value).collect(),
                                    Some(success.value),
                                    module,
                                    state.span,
                                    *signal,
                                );
                            }
                        }
                        self.start_owned_values(
                            success.owned.into_iter().map(|owned| owned.value).collect(),
                            module,
                            state.span,
                            AfterCleanup::Value(success.value),
                        )
                    }
                    Err(failure) => self.start_owned_values(
                        failure.owned.into_iter().map(|owned| owned.value).collect(),
                        module,
                        state.span,
                        AfterCleanup::Signal(Signal::Panic(*failure.panic)),
                    ),
                }
            }
            CallTarget::StructCtor(id) => Action::Value(Value::Struct {
                id,
                fields: Heap::new(state.params),
            }),
            CallTarget::StructUpdate(_) => {
                let mut state = state;
                let Some(Value::Struct { id, mut fields }) = state.given_values[0].take() else {
                    unreachable!("a checked update base is a struct")
                };
                let slots = fields.make_mut();
                for (field, (source, value)) in state.res.args.iter().zip(state.params).enumerate()
                {
                    if !matches!(source, ArgSource::Given(0)) {
                        slots[field] = value;
                    }
                }
                Action::Value(Value::Struct { id, fields })
            }
            CallTarget::Variant(id, variant) => Action::Value(Value::Enum {
                id,
                variant,
                payload: Heap::new(state.params),
            }),
            CallTarget::Value => unreachable!("value call is dispatched separately"),
            CallTarget::Requirement {
                requirement, bound, ..
            } => {
                let Value::Tuple(parts) = self.held_dictionary(bound) else {
                    unreachable!("a dictionary is a tuple")
                };
                let Value::Int(index) = parts[0] else {
                    unreachable!("a dictionary starts with its conformance")
                };
                let conformance = self
                    .interp
                    .world()
                    .conformance_info(ConformanceId(index as u32));
                let id = conformance.implementations[requirement as usize]
                    .expect("a conformance in a checked program implements every requirement");
                let mut params = state.params;
                params.extend(parts[1..].iter().cloned());
                self.enter_named(
                    id,
                    params,
                    (state.writebacks, Some(state.expr)),
                    module,
                    state.span,
                    CallAdmission::Guest,
                    false,
                )
            }
        }
    }

    /// The current function's dictionary for its bound `bound`.
    fn held_dictionary(&self, bound: u32) -> Value {
        let frame = self.frame();
        match frame.dictionaries {
            Some(first) => self.interp.read_slot(frame, first + bound),
            None => frame.captures[bound as usize].read(),
        }
    }

    /// The dictionaries a call passes, built from how its types meet its
    /// callee's bounds: each is its conformance's index, then the
    /// dictionaries for that conformance's own bounds.
    fn dictionaries(&self, steps: &[Evidence]) -> Vec<Value> {
        let mut built = Vec::new();
        let mut open: Vec<(Vec<Value>, usize)> = Vec::new();
        for step in steps {
            let mut value = match *step {
                Evidence::Bound(bound) => self.held_dictionary(bound),
                Evidence::Conformance(id) => {
                    let nested = self.interp.world().conformance_info(id).witnesses.len();
                    let parts = vec![Value::Int(i64::from(id.0))];
                    if nested > 0 {
                        open.push((parts, nested));
                        continue;
                    }
                    Value::Tuple(Heap::new(parts))
                }
            };
            loop {
                let Some((parts, remaining)) = open.last_mut() else {
                    built.push(value);
                    break;
                };
                parts.push(value);
                *remaining -= 1;
                if *remaining > 0 {
                    break;
                }
                let (parts, _) = open.pop().expect("an open dictionary");
                value = Value::Tuple(Heap::new(parts));
            }
        }
        built
    }

    pub(super) fn next_value_arg(&mut self, mut state: ValueCall) -> Action {
        if state.next == state.args.len() {
            for arg in state.args.iter() {
                self.forget_expr(arg.value);
            }
            if let Some((module, expr)) = state.wrap {
                self.conts.push(Cont::Wrap { module, expr });
            }
            return self.enter_value(state.callee, state.values, state.module, state.span);
        }
        let expr = state.args[state.next].value;
        state.next += 1;
        self.conts.push(Cont::ValueArg(state));
        Action::Eval(expr)
    }

    fn enter_value(
        &mut self,
        callee: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Action {
        match callee {
            Value::Closure(closure) => self.enter_closure(&closure, args, module, span),
            Value::Fn(value) => {
                let id = self.interp.world().fn_id(value.module, value.site);
                self.enter_named(
                    id,
                    args,
                    (Vec::new(), None),
                    module,
                    span,
                    CallAdmission::Guest,
                    false,
                )
            }
            Value::Builtin(id) => {
                let kind = self.interp.world().builtin(id).kind;
                match self.interp.run_builtin(kind, args, &[], module, span) {
                    Ok(success) => {
                        debug_assert!(success.writeback.is_none(), "inout builtins are not values");
                        self.start_owned_values(
                            success.owned.into_iter().map(|owned| owned.value).collect(),
                            module,
                            span,
                            AfterCleanup::Value(success.value),
                        )
                    }
                    Err(failure) => self.start_owned_values(
                        failure.owned.into_iter().map(|owned| owned.value).collect(),
                        module,
                        span,
                        AfterCleanup::Signal(Signal::Panic(*failure.panic)),
                    ),
                }
            }
            Value::StructCtor(id) => Action::Value(Value::Struct {
                id,
                fields: Heap::new(args),
            }),
            Value::VariantCtor(id, variant) => Action::Value(Value::Enum {
                id,
                variant,
                payload: Heap::new(args),
            }),
            _ => unreachable!("non-callable value survived checking"),
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one named-call entry takes its delivery, site, admission and plan"
    )]
    pub(super) fn enter_named(
        &mut self,
        id: FnId,
        args: Vec<Value>,
        delivery: (Vec<(usize, Place)>, Option<ExprId>),
        caller_module: ModuleId,
        span: Span,
        admission: CallAdmission,
        copy: bool,
    ) -> Action {
        let (writebacks, expr) = delivery;
        let info = self.interp.world().fn_info(id);
        assert_eq!(
            args.len(),
            info.params.len() + info.witnesses.len(),
            "a named function is entered with its arguments and one dictionary per interface bound"
        );
        let (module, body, callee, patterns) = (
            info.module,
            info.body,
            CallableIdentity {
                module: info.module,
                span: info.span,
                name: info.name.clone(),
            },
            info.params
                .iter()
                .map(|param| param.pattern)
                .collect::<Vec<_>>(),
        );
        self.interp.stack.push(StackEntry {
            name: callee.name.clone(),
            module: caller_module,
            span,
        });
        let params = args.len();
        let mut frame = self.interp.new_frame(module, body);
        frame.dictionaries = Some(patterns.len() as u32);
        frame.copy_variant = copy.then_some(id);
        for (index, value) in args.into_iter().enumerate() {
            self.interp.write_slot(&mut frame, index as u32, value);
        }
        let mut bound = Vec::new();
        let (ownership, refusal) = match self.interp.depth.enter(admission) {
            Ok(ownership) => (ownership, None),
            Err(refusal) => (CallOwnership::Refused, Some(refusal)),
        };
        if refusal.is_some() {
            let read: Vec<bool> = self
                .interp
                .world()
                .fn_info(id)
                .params
                .iter()
                .map(|param| param.read)
                .collect();
            let mut drops = OwnedDrop::parameters(params as u32);
            drops.retain(|drop| !read.get(drop.slot as usize).copied().unwrap_or(false));
            frame.entry_drops = Some(drops);
            frame.closing = false;
        } else {
            for (index, pattern) in patterns.into_iter().enumerate() {
                let value = self.interp.read_slot(&frame, index as u32);
                let span = self.interp.ast(frame.module).pat(pattern).span;
                bound.push((
                    self.interp.pattern_leaves(&mut frame, pattern, &value),
                    span,
                ));
                self.interp.bind_irrefutable(&mut frame, pattern, value);
            }
        }
        self.frames.push(frame);
        self.conts.push(Cont::Call(CallBoundary {
            expr,
            writebacks,
            module: caller_module,
            span,
            ownership,
        }));
        if let Some(refusal) = refusal {
            let mut panic = Panic::resource_limit(
                refusal.at(
                    TaskKey::ROOT,
                    FailureSite::Source {
                        module: caller_module,
                        span,
                    },
                    callee,
                ),
                caller_module,
                span,
                self.interp.stack.clone(),
            );
            panic.unwind_module = module;
            panic.unwind_span = self.interp.ast(module).expr(body).span;
            return Action::Signal(Signal::Panic(panic));
        }
        self.after_bindings(bound, Resume::Scoped(body))
    }

    fn enter_closure(
        &mut self,
        closure: &ClosureValue,
        args: Vec<Value>,
        caller_module: ModuleId,
        span: Span,
    ) -> Action {
        self.interp.stack.push(StackEntry {
            name: "fn(..)".to_string(),
            module: caller_module,
            span,
        });
        let expr = self.interp.ast(closure.module).closure_expr(closure.site);
        let mut frame = self.interp.new_frame(closure.module, expr);
        frame.captures = closure.captures.clone();
        if closure.copy {
            frame.copy_variant = Some(
                self.interp
                    .checked
                    .copy_owner(closure.module, expr)
                    .expect("a Copy closure belongs to a Copy plan"),
            );
        }
        let param_count = args.len() as u32;
        for (index, value) in args.into_iter().enumerate() {
            self.interp.write_slot(&mut frame, index as u32, value);
        }
        let ast::ExprKind::Closure { params, body, .. } =
            self.interp.ast(closure.module).expr(expr).kind.clone()
        else {
            unreachable!("closure value points at a closure expression")
        };
        let mut bound = Vec::new();
        let (ownership, refusal) = match self.interp.depth.enter(CallAdmission::Guest) {
            Ok(ownership) => (ownership, None),
            Err(refusal) => (CallOwnership::Refused, Some(refusal)),
        };
        if refusal.is_some() {
            frame.entry_drops = Some(OwnedDrop::parameters(param_count));
        } else {
            for (index, param) in params.into_iter().enumerate() {
                let value = self.interp.read_slot(&frame, index as u32);
                let span = self.interp.ast(frame.module).pat(param.pattern).span;
                bound.push((
                    self.interp
                        .pattern_leaves(&mut frame, param.pattern, &value),
                    span,
                ));
                self.interp
                    .bind_irrefutable(&mut frame, param.pattern, value);
            }
        }
        self.frames.push(frame);
        self.conts.push(Cont::Call(CallBoundary {
            expr: None,
            writebacks: Vec::new(),
            module: caller_module,
            span,
            ownership,
        }));
        if let Some(refusal) = refusal {
            let mut panic = Panic::resource_limit(
                refusal.at(
                    TaskKey::ROOT,
                    FailureSite::Source {
                        module: caller_module,
                        span,
                    },
                    CallableIdentity {
                        module: closure.module,
                        span: self.interp.ast(closure.module).expr(expr).span,
                        name: "fn(..)".to_string(),
                    },
                ),
                caller_module,
                span,
                self.interp.stack.clone(),
            );
            panic.unwind_module = closure.module;
            panic.unwind_span = self.interp.ast(closure.module).expr(body).span;
            return Action::Signal(Signal::Panic(panic));
        }
        self.after_bindings(bound, Resume::Scoped(body))
    }

    fn delivery_drops(&mut self, call: ExprId, ordinal: u32) {
        let drops = self
            .ownership()
            .writeback_drops(call, ordinal)
            .expect("checked failed-delivery ordinal has a caller plan")
            .iter()
            .cloned()
            .map(OwnedDrop::from)
            .collect();
        self.frames
            .last_mut()
            .expect("delivery caller frame")
            .entry_drops = Some(drops);
    }

    pub(super) fn finish_call(&mut self, call: CallBoundary, value: Value) -> Action {
        let finals = {
            let frame = self.frames.last_mut().expect("callee frame");
            call.writebacks
                .iter()
                .map(|(param, place)| (place.clone(), self.interp.take_slot(frame, *param as u32)))
                .collect::<Vec<_>>()
        };
        self.frames.pop().expect("callee frame");
        self.interp.stack.pop().expect("callee stack entry");
        let mut finals = finals.into_iter().enumerate();
        while let Some((ordinal, (place, final_value))) = finals.next() {
            if let Err((signal, final_value)) = self.write_place(&place, final_value) {
                let mut owned = vec![final_value];
                owned.extend(finals.map(|(_, (_, value))| value));
                self.delivery_drops(
                    call.expr.expect("named writeback has its checked call"),
                    ordinal as u32,
                );
                return self.next_abandon(Abandon {
                    drops: Vec::new(),
                    next: 0,
                    leaves: cleanup_values(owned, self.interp.world()),
                    tail: cleanup_plan(value, self.interp.world(), &[]),
                    module: call.module,
                    span: call.span,
                    after: AfterCleanup::Signal(*signal),
                    retire: Some(call.ownership),
                });
            }
        }
        call.ownership.retire(&mut self.interp.depth);
        Action::Value(value)
    }
}
