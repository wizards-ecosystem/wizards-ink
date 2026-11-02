use crate::ast::{self, ExprId, ExprKind};
use crate::check::types::{ConformanceId, FnId, InterfaceId, ModuleId, Ty};
use crate::check::world::Evidence;
use crate::check::{ArgSource, CallRes, CallTarget, InoutMode};
use crate::span::Span;
use crate::vm::code::{
    Callee, CleanupDrop, CleanupPlan, DictionaryCallDecl, Mode as OperandMode, Op, Operand,
    OwnershipClass, ParamDecl, ParamMode, Place, Proj, Reg, Root, ScalarType, Writeback,
};

use super::{Compiler, moved_or_copied, param_mode, scalar_type};

struct CallState {
    expr: ExprId,
    module: ModuleId,
    resolution: CallRes,
    mark: u32,
    window: Reg,
    args: std::iter::Enumerate<std::vec::IntoIter<ast::Arg>>,
    optional: bool,
    dst: Reg,
    span: Span,
    writebacks: Vec<Writeback>,
    filled: Vec<bool>,
    receiver_reg: Option<Reg>,
    none_jump: Option<(usize, Option<Reg>)>,
    given: Vec<Reg>,
    /// Per parameter: a linear argument the call borrows rather than takes.
    borrowed: Vec<bool>,
    /// Whether a borrowed argument is a temporary the call cleans after it.
    read_temps: bool,
    /// Registers that hold only a borrow, released as plain temporaries.
    lent: Vec<Reg>,
}

impl CallState {
    fn seat(&self, want: &dyn Fn(&ArgSource) -> bool) -> Option<(Reg, u32)> {
        self.resolution
            .args
            .iter()
            .position(want)
            .map(|param| (self.window + param as u32, param as u32))
    }
}

#[derive(Clone, Copy)]
struct BoundCall {
    dst: Reg,
    window: Reg,
    count: u32,
    writebacks: u32,
    span: Span,
}

struct ErasedRequirement {
    params: Vec<ParamDecl>,
    returns: Option<ScalarType>,
    return_ownership: OwnershipClass,
}

#[derive(Clone, Copy)]
struct DictionaryArm {
    id: ConformanceId,
    implementation: FnId,
    size: u32,
}

struct DictionaryDispatch {
    call: BoundCall,
    erased: ErasedRequirement,
    dictionary: Reg,
    #[expect(
        clippy::option_option,
        reason = "outer: whether a hint is set; inner: the scalar it names, or none"
    )]
    hint: Option<Option<ScalarType>>,
}

struct SeatedArguments {
    lent: Vec<Reg>,
    read_defaults: Vec<Reg>,
}

struct DefaultSeat {
    default: ExprId,
    param: usize,
    slot: Reg,
    copy: Option<FnId>,
    span: Span,
}

/// A dictionary being built: its conformance's index at `start`, then its own bounds' dictionaries.
struct OpenDictionary {
    dst: Reg,
    start: Reg,
    size: u32,
    filled: u32,
}

impl<'checked> Compiler<'checked> {
    /// The `Err` a converting `try` returns: the operand's error, converted as the checker chose, wrapped.
    pub(super) fn convert_error(
        &mut self,
        expr: ExprId,
        operand: ExprId,
        value: Reg,
        span: Span,
    ) -> Reg {
        let module = self.module();
        let resolution = self.tables(module).call_resolutions[&expr].clone();
        let Ty::Enum(_, parts) = &self.tables(module).expr_tys[&operand] else {
            unreachable!("a checked try operand is a Result")
        };
        let error_ty = parts[1].clone();
        let target_ty = self.conversion_target_ty(expr, resolution.target);
        let window = self.temps(1 + self.dictionary_registers(resolution.target));
        self.move_error_into_window(operand, value, window, &error_ty, span);
        let converted = self.temp();
        let target_ownership = self.declare_value(converted, module, &target_ty);
        self.call_conversion(expr, resolution.target, converted, window, span);
        self.wrap_converted_error(converted, target_ownership, span)
    }

    pub(super) fn call_value(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: Vec<ast::Arg>,
        dst: Reg,
        span: Span,
    ) {
        let mark = self.mark();
        self.after_temp(callee, move |this, callee_reg| {
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    this.emit_value_call(expr, callee_reg, values, dst, span);
                    this.release(mark);
                }),
            );
        });
    }

    pub(super) fn call_field_value(
        &mut self,
        expr: ExprId,
        base: ExprId,
        args: Vec<ast::Arg>,
        optional: bool,
        dst: Reg,
        span: Span,
    ) {
        let module = self.module();
        let mark = self.mark();
        self.after_read(base, move |this, mut callee| {
            let mut none_jump = None;
            if optional {
                none_jump = Some(this.jump_unless_some(callee, span));
                callee = this.borrow_payload(callee, span);
            }
            let field = this.tables(module).field_resolutions[&expr];
            let function = this.temp();
            this.note_ownership(function, OwnershipClass::Counted);
            this.emit_field(function, callee, OperandMode::Copy, field, span);
            let callee = function;
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    this.emit_value_call(expr, callee, values, dst, span);
                    if optional {
                        this.join_optional(
                            expr,
                            dst,
                            none_jump.expect("optional call has a jump"),
                            span,
                        );
                    }
                    this.complete_expr(expr, dst, span, false);
                    this.release(mark);
                }),
            );
        });
    }

    pub(super) fn call(
        &mut self,
        expr: ExprId,
        receiver: Option<ExprId>,
        args: Vec<ast::Arg>,
        optional: bool,
        dst: Reg,
        span: Span,
    ) {
        let module = self.module();
        let resolution = self.tables(module).call_resolutions[&expr].clone();
        let mark = self.mark();
        let takes_receiver = resolution
            .args
            .iter()
            .any(|source| matches!(source, ArgSource::Receiver));
        let first_inout = self.first_param_inout(resolution.target);
        let window =
            self.temps(resolution.args.len() as u32 + self.dictionary_registers(resolution.target));
        let filled = vec![false; resolution.args.len()];
        let borrowed = vec![false; resolution.args.len()];
        let given = Vec::with_capacity(args.len());
        let mut state = CallState {
            expr,
            module,
            resolution,
            mark,
            window,
            args: args.into_iter().enumerate(),
            optional,
            dst,
            span,
            writebacks: Vec::new(),
            filled,
            receiver_reg: None,
            none_jump: None,
            given,
            borrowed,
            read_temps: false,
            lent: Vec::new(),
        };
        let Some(base) = receiver.filter(|_| takes_receiver) else {
            return self.call_arguments(state);
        };
        let seat = state.seat(&|source| matches!(source, ArgSource::Receiver));
        if first_inout {
            self.inout_receiver(state, base, seat);
        } else if let Some((_, param)) = seat
            && self.read_borrows(&state.resolution.target, param, base)
        {
            state.borrowed[param as usize] = true;
            self.borrowed_receiver(state, base);
        } else {
            self.owned_receiver(state, base);
        }
    }

    fn conversion_target_ty(&mut self, expr: ExprId, target: CallTarget) -> Ty {
        let module = self.module();
        match target {
            CallTarget::Fn(id) => {
                let args = self
                    .tables(module)
                    .call_type_args
                    .get(&expr)
                    .cloned()
                    .unwrap_or_default();
                self.checked
                    .world
                    .fn_info(id)
                    .return_type
                    .instantiate(&args)
            }
            CallTarget::Requirement { bound, .. } => {
                let lexical = self
                    .frame_mut()
                    .lexical_fn
                    .expect("a requirement has a named lexical witness owner");
                self.checked.world.fn_info(lexical).witnesses[bound as usize].args[0].clone()
            }
            _ => unreachable!("a conversion calls a function"),
        }
    }

    /// The window registers after a call's arguments: one per dictionary it passes.
    fn dictionary_registers(&self, target: CallTarget) -> u32 {
        let world = &self.checked.world;
        match target {
            CallTarget::Fn(id) => world.fn_info(id).witnesses.len() as u32,
            CallTarget::Requirement { interface, .. } => world
                .conformances
                .iter()
                .filter(|conformance| conformance.interface == Some(interface))
                .map(|conformance| conformance.witnesses.len() as u32)
                .max()
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn move_error_into_window(
        &mut self,
        operand: ExprId,
        value: Reg,
        window: Reg,
        error_ty: &Ty,
        span: Span,
    ) {
        let module = self.module();
        let moved = self.ownership().linear_expr(operand);
        self.declare_value(window, module, error_ty);
        self.emit_field(window, value, moved_or_copied(moved), 0, span);
        if moved {
            let plan = self.intern_plan(CleanupPlan::scope(vec![CleanupDrop {
                slot: value,
                moved: vec![vec![0]],
            }]));
            let scratch = self.temp();
            self.emit(Op::Cleanup(scratch, plan), span);
        }
    }

    fn call_conversion(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        converted: Reg,
        window: Reg,
        span: Span,
    ) {
        let module = self.module();
        match target {
            CallTarget::Fn(id) => {
                let passed = match self.tables(module).dictionaries.get(&expr).cloned() {
                    Some(steps) => self.pass_dictionaries(window + 1, &steps, span, &[]),
                    None => 0,
                };
                let pc = self.emit_pending(
                    Op::Call(converted, Callee::Fn(id), window, 1 + passed, 0),
                    span,
                    &[],
                );
                let from_copy = self.frame().copy_variant.is_some();
                if self.checked.copy_call(module, expr, from_copy) {
                    self.frame_mut().copy_calls.push(pc as u32);
                }
            }
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => {
                let call = BoundCall {
                    dst: converted,
                    window,
                    count: 1,
                    writebacks: 0,
                    span,
                };
                self.call_through_bound(call, interface, requirement, bound, &[]);
            }
            _ => unreachable!("a conversion calls a function"),
        }
    }

    fn wrap_converted_error(
        &mut self,
        converted: Reg,
        target_ownership: OwnershipClass,
        span: Span,
    ) -> Reg {
        let wrapped = self.temps(1);
        self.note_ownership(wrapped, target_ownership);
        self.emit(
            Op::Assign(wrapped, Operand::local(converted, OperandMode::Move)),
            span,
        );
        let error = self.temp();
        self.note_ownership(
            error,
            if target_ownership == OwnershipClass::Linear {
                OwnershipClass::Linear
            } else {
                OwnershipClass::Counted
            },
        );
        let result = self.checked.world.result;
        self.emit_pending(
            Op::Call(error, Callee::Variant(result, 1), wrapped, 1, 0),
            span,
            &[],
        );
        error
    }

    fn emit_value_call(
        &mut self,
        expr: ExprId,
        callee: Reg,
        values: Vec<Reg>,
        dst: Reg,
        span: Span,
    ) {
        let count = values.len() as u32;
        let start = self.temps(count);
        let mut pending = self.pre_call_drops(expr);
        for (index, value) in values.into_iter().enumerate() {
            self.seat_call_arg(&mut pending, start + index as u32, value, true, span);
        }
        self.emit_pending(
            Op::Call(dst, Callee::Value(callee), start, count, 0),
            span,
            &pending,
        );
    }

    fn first_param_inout(&self, target: CallTarget) -> bool {
        match target {
            CallTarget::Fn(id) => self
                .checked
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|param| param.inout),
            CallTarget::Builtin(id) => self.checked.world.builtin(id).first_inout,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.checked.world.interface_info(interface).requirements[requirement as usize]
                .params
                .first()
                .is_some_and(|param| param.inout),
            _ => false,
        }
    }

    fn call_arguments(&mut self, mut state: CallState) {
        let Some((index, arg)) = state.args.next() else {
            return self.finish_call(state);
        };
        let module = state.module;
        if arg.by_ref {
            let at = self.ast(module).expr(arg.value).span;
            self.place_of(
                arg.value,
                Box::new(move |this, (root, path)| {
                    let index = index as u32;
                    let (slot, param) = state
                        .seat(
                            &|source| matches!(source, ArgSource::Given(given) if *given == index),
                        )
                        .expect("a ref argument is a parameter");
                    this.record_writeback(&mut state, param, (root, path), at);
                    state.given.push(slot);
                    this.call_arguments(state);
                }),
            );
            return;
        }
        let seat = state
            .seat(&|source| matches!(source, ArgSource::Given(given) if *given as usize == index));
        if let Some((_, param)) = seat
            && self.read_borrows(&state.resolution.target, param, arg.value)
        {
            state.borrowed[param as usize] = true;
            self.after_borrow(arg.value, state, move |this, mut state, value| {
                state.given.push(value);
                this.call_arguments(state);
            });
            return;
        }
        self.after_temp(arg.value, move |this, value| {
            state.given.push(value);
            this.call_arguments(state);
        });
    }

    fn inout_receiver(&mut self, mut state: CallState, base: ExprId, seat: Option<(Reg, u32)>) {
        let module = state.module;
        let at = self.ast(module).expr(base).span;
        self.place_of(
            base,
            Box::new(move |this, (root, path)| {
                let (_, param) = seat.expect("an inout receiver is a parameter");
                this.record_writeback(&mut state, param, (root, path), at);
                this.call_arguments(state);
            }),
        );
    }

    /// Whether `param` is `read` and its argument linear, so the call borrows and the caller keeps it.
    fn read_borrows(&self, target: &CallTarget, param: u32, arg: ExprId) -> bool {
        self.checked.world.param_is_read(target, param as usize)
            && self.ownership().linear_expr(arg)
    }

    fn borrowed_receiver(&mut self, state: CallState, base: ExprId) {
        let (optional, span) = (state.optional, state.span);
        self.after_borrow(base, state, move |this, mut state, reg| {
            if optional {
                state.none_jump = Some((this.jump_unless_some(reg, span), None));
                state.receiver_reg = Some(this.borrow_payload(reg, span));
            } else {
                state.receiver_reg = Some(reg);
            }
            this.call_arguments(state);
        });
    }

    fn owned_receiver(&mut self, mut state: CallState, base: ExprId) {
        let optional = state.optional;
        self.after_temp(base, move |this, reg| {
            if optional {
                this.take_optional_receiver(&mut state, base, reg);
            }
            state.receiver_reg = Some(reg);
            this.call_arguments(state);
        });
    }

    /// The count of dictionaries seated from `first` on, each its conformance's index and its bounds'.
    fn pass_dictionaries(
        &mut self,
        first: Reg,
        steps: &[Evidence],
        span: Span,
        pending: &[CleanupDrop],
    ) -> u32 {
        let mut open: Vec<OpenDictionary> = Vec::new();
        let mut passed = 0;
        for step in steps {
            let dst = match open.last() {
                Some(parent) => parent.start + 1 + parent.filled,
                None => first + passed,
            };
            self.note_ownership(dst, OwnershipClass::Counted);
            match *step {
                Evidence::Bound(bound) => {
                    let root = self.dictionary_root(bound);
                    self.emit_pending(
                        Op::Load(dst, Operand::at(root, 0, OperandMode::Copy)),
                        span,
                        pending,
                    );
                }
                Evidence::Conformance(id) => {
                    let size = self.checked.world.conformance_info(id).witnesses.len() as u32;
                    let start = self.temps(1 + size);
                    self.emit_pending(Op::Int(start, i64::from(id.0)), span, pending);
                    if size > 0 {
                        open.push(OpenDictionary {
                            dst,
                            start,
                            size,
                            filled: 0,
                        });
                        continue;
                    }
                    self.emit_pending(Op::Tuple(dst, start, 1), span, pending);
                }
            }
            loop {
                let Some(parent) = open.last_mut() else {
                    passed += 1;
                    break;
                };
                parent.filled += 1;
                if parent.filled < parent.size {
                    break;
                }
                let done = open.pop().expect("an open dictionary");
                self.emit_pending(
                    Op::Tuple(done.dst, done.start, 1 + done.size),
                    span,
                    pending,
                );
            }
        }
        passed
    }

    /// A call of the implementation the `bound` dictionary names, its own dictionaries after the arguments.
    fn call_through_bound(
        &mut self,
        call: BoundCall,
        interface: InterfaceId,
        requirement: u32,
        bound: u32,
        pending: &[CleanupDrop],
    ) {
        let BoundCall { dst, span, .. } = call;
        let erased = self.erased_requirement(interface, requirement, bound);
        let arms = self.conformance_arms(interface, requirement);
        if arms.is_empty() {
            return self.panic_without_conformance(interface, span, pending);
        }
        let dictionary = self.temp();
        self.note_ownership(dictionary, OwnershipClass::Counted);
        let root = self.dictionary_root(bound);
        self.emit_pending(
            Op::Load(dictionary, Operand::at(root, 0, OperandMode::Copy)),
            span,
            pending,
        );
        let index = self.temp();
        self.note_ownership(index, OwnershipClass::Counted);
        {
            let operand = self.field_operand(dictionary, OperandMode::Copy, 0);
            self.emit_pending(Op::Load(index, operand), span, pending)
        };
        let hint = self
            .frame_mut()
            .scalar_hints
            .get(dst as usize)
            .copied()
            .flatten();
        let dispatch = DictionaryDispatch {
            call,
            erased,
            dictionary,
            hint,
        };
        let mut ends = Vec::new();
        for (position, arm) in arms.iter().copied().enumerate() {
            let next = (position + 1 < arms.len())
                .then(|| self.test_conformance(arm.id, index, span, pending));
            self.call_implementation(&dispatch, arm, pending);
            if let Some(next) = next {
                ends.push(self.emit(Op::Jump(0), span));
                let here = self.here();
                self.patch(next, here);
            }
        }
        let end = self.here();
        for jump in ends {
            self.patch(jump, end);
        }
    }

    fn finish_call(&mut self, mut state: CallState) {
        let (expr, mark, dst, span, read_temps) = (
            state.expr,
            state.mark,
            state.dst,
            state.span,
            state.read_temps,
        );
        let mut pending = self.pre_call_drops(expr);
        let copy = match state.resolution.target {
            CallTarget::Fn(id)
                if self.checked.copy_call(
                    self.module(),
                    expr,
                    self.frame().copy_variant.is_some(),
                ) =>
            {
                Some(id)
            }
            _ => None,
        };
        if let CallTarget::StructUpdate(_) = state.resolution.target {
            self.struct_update(
                expr,
                &state.resolution.args,
                &state.given,
                dst,
                &mut pending,
                span,
            );
            self.release(mark);
            return;
        }
        let seated = self.seat_arguments(&state, copy, &mut pending);
        let writebacks = std::mem::take(&mut state.writebacks);
        let writebacks = self.writeback_table(&state, writebacks, &pending);
        self.emit_call(&state, writebacks, copy, &pending);
        for &reg in state.lent.iter().chain(&seated.lent) {
            self.note_ownership(reg, OwnershipClass::None);
        }
        if read_temps || !seated.read_defaults.is_empty() {
            let owners = seated
                .read_defaults
                .into_iter()
                .rev()
                .map(CleanupDrop::intact)
                .collect();
            self.complete_expr_with_owners(expr, dst, span, false, owners);
        }
        if state.optional {
            self.finish_optional_call(&state);
        }
        self.release(mark);
    }

    fn record_writeback(
        &mut self,
        state: &mut CallState,
        param: u32,
        (root, path): (Root, u32),
        at: Span,
    ) {
        state.filled[param as usize] = true;
        let fact = state
            .resolution
            .inout_sources
            .iter()
            .find(|fact| fact.param == param)
            .expect("a checked inout source");
        let ownership = self.ownership_class(state.module, &fact.ty, &self.frame().param_bounds);
        state.writebacks.push(Writeback {
            param,
            ownership,
            source: Operand::at(root, path, OperandMode::Move),
            span: at,
            return_plan: 0,
        });
    }

    /// A place is borrowed where it stands; anything else goes in a temporary the call cleans after.
    fn after_borrow(
        &mut self,
        expr: ExprId,
        mut state: CallState,
        next: impl FnOnce(&mut Self, CallState, Reg) + 'checked,
    ) {
        if self.read_place(expr) {
            let dst = self.temp();
            self.borrow_place(expr, dst, move |this| {
                state.lent.push(dst);
                next(this, state, dst);
            });
        } else {
            state.read_temps = true;
            self.after_temp(expr, move |this, reg| next(this, state, reg));
        }
    }

    fn take_optional_receiver(&mut self, state: &mut CallState, base: ExprId, reg: Reg) {
        let (module, span) = (state.module, state.span);
        let mode = self.source_mode(base);
        let jump = self.jump_unless_some(reg, span);
        state.none_jump = Some((jump, (mode == OperandMode::Move).then_some(reg)));
        let payload = self.temp();
        let Ty::Enum(_, types) = &self.tables(module).expr_tys[&base] else {
            unreachable!("checked optional receiver")
        };
        let ty = &types[0];
        self.declare_value(payload, module, ty);
        self.emit_field(payload, reg, mode, 0, span);
        if mode == OperandMode::Move {
            self.dispose_residue(reg, vec![vec![0]], span);
        }
        self.move_into(reg, payload, span);
    }

    fn dictionary_root(&mut self, bound: u32) -> Root {
        match self.frame_mut().dictionaries {
            Some(first) => Root::Local(first + bound),
            None => Root::Capture(bound),
        }
    }

    fn erased_requirement(
        &self,
        interface: InterfaceId,
        requirement: u32,
        bound: u32,
    ) -> ErasedRequirement {
        let checked = self.checked;
        let world = &checked.world;
        let lexical = self
            .frame()
            .lexical_fn
            .expect("a requirement has a named lexical witness owner");
        let witness = &world.fn_info(lexical).witnesses[bound as usize];
        let mut substitution = witness.args.clone();
        substitution.push(Ty::Param(witness.param));
        let bounds = &self.frame().param_bounds;
        let params: Vec<ParamDecl> = world.interface_info(interface).requirements
            [requirement as usize]
            .params
            .iter()
            .map(|param| ParamDecl {
                mode: param_mode(param.inout, param.read),
                ownership: self.ownership_class(
                    self.module(),
                    &param.ty.instantiate(&substitution),
                    bounds,
                ),
            })
            .collect();
        let erased_return = world.interface_info(interface).requirements[requirement as usize]
            .return_type
            .instantiate(&substitution);
        let returns = scalar_type(&erased_return);
        let return_ownership = self.ownership_class(self.module(), &erased_return, bounds);
        ErasedRequirement {
            params,
            returns,
            return_ownership,
        }
    }

    fn conformance_arms(&self, interface: InterfaceId, requirement: u32) -> Vec<DictionaryArm> {
        self.checked
            .world
            .conformances
            .iter()
            .enumerate()
            .filter(|(_, conformance)| conformance.interface == Some(interface))
            .map(|(index, conformance)| {
                let implementation = conformance.implementations[requirement as usize]
                    .expect("a conformance in a checked program implements every requirement");
                DictionaryArm {
                    id: ConformanceId(index as u32),
                    implementation,
                    size: conformance.witnesses.len() as u32,
                }
            })
            .collect()
    }

    fn panic_without_conformance(
        &mut self,
        interface: InterfaceId,
        span: Span,
        pending: &[CleanupDrop],
    ) {
        let world = &self.checked.world;
        let text = format!(
            "no type conforms to `{}`, so nothing reaches this call",
            world.interface_info(interface).name
        );
        let pool = self.program.intern_string(&text);
        let reg = self.temp();
        self.emit_pending(Op::Str(reg, pool), span, pending);
        self.emit_pending(Op::Panic(reg), span, pending);
    }

    fn test_conformance(
        &mut self,
        id: ConformanceId,
        index: Reg,
        span: Span,
        pending: &[CleanupDrop],
    ) -> usize {
        let wanted = self.temp();
        self.emit_pending(Op::Int(wanted, i64::from(id.0)), span, pending);
        let same = self.temp();
        self.emit_pending(Op::Eq(same, index, wanted), span, pending);
        self.emit_pending(Op::JumpIfFalse(same, 0), span, pending)
    }

    fn call_implementation(
        &mut self,
        dispatch: &DictionaryDispatch,
        arm: DictionaryArm,
        pending: &[CleanupDrop],
    ) {
        let BoundCall {
            dst,
            window,
            count,
            writebacks,
            span,
        } = dispatch.call;
        let (dictionary, hint) = (dispatch.dictionary, dispatch.hint);
        let DictionaryArm {
            implementation,
            size,
            ..
        } = arm;
        let erased = &dispatch.erased.params;
        let (returns, return_ownership) =
            (dispatch.erased.returns, dispatch.erased.return_ownership);
        for nested in 0..size {
            self.note_ownership(window + count + nested, OwnershipClass::Counted);
            {
                let operand = self.field_operand(dictionary, OperandMode::Copy, 1 + nested);
                self.emit_pending(Op::Load(window + count + nested, operand), span, pending)
            };
        }
        let target = if hint.flatten() == returns {
            if let Some(hint) = hint {
                self.set_scalar_hint(dst, hint);
            }
            dst
        } else {
            let result = self.temp();
            self.set_scalar_hint(result, returns);
            result
        };
        self.note_ownership(target, return_ownership);
        let declaration = self.program.dictionary_calls.len() as u32;
        self.program.dictionary_calls.push(DictionaryCallDecl {
            function: implementation,
            params: erased
                .iter()
                .copied()
                .chain((0..size).map(|_| ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: OwnershipClass::Counted,
                }))
                .collect(),
        });
        self.emit_pending(
            Op::Call(
                target,
                Callee::Dictionary(declaration),
                window,
                count + size,
                writebacks,
            ),
            span,
            pending,
        );
        if target != dst {
            self.emit(
                Op::Assign(dst, Operand::local(target, OperandMode::Move)),
                span,
            );
        }
    }

    /// The base becomes the result and each replacement is written in: unshared storage is reused.
    fn struct_update(
        &mut self,
        expr: ExprId,
        sources: &[ArgSource],
        given: &[Reg],
        dst: Reg,
        pending: &mut [CleanupDrop],
        span: Span,
    ) {
        let module = self.module();
        let args = match &self.ast(module).expr(expr).kind {
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => args.clone(),
            _ => unreachable!("an update is a call"),
        };
        self.seat_call_arg(pending, dst, given[0], false, span);
        for (field, source) in sources.iter().enumerate() {
            let ArgSource::Given(index) = *source else {
                unreachable!("an update field is given or kept")
            };
            if index == 0 {
                continue;
            }
            let src = given[index as usize];
            let mode = moved_or_copied(pending.iter().any(|drop| drop.slot == src));
            let arg = &args[index as usize];
            let end = self.ast(module).expr(arg.value).span;
            let at = Span::new(
                arg.label
                    .as_ref()
                    .map_or(end.start, |label| label.span.start),
                end.end,
            );
            let path = self.intern_path(vec![Proj::Field(field as u32)]);
            self.emit(
                Op::WritePath(
                    Place {
                        root: Root::Local(dst),
                        path,
                    },
                    Operand::local(src, mode),
                ),
                at,
            );
        }
    }

    fn seat_arguments(
        &mut self,
        state: &CallState,
        copy: Option<FnId>,
        pending: &mut Vec<CleanupDrop>,
    ) -> SeatedArguments {
        let (resolution, filled, borrowed, given) = (
            &state.resolution,
            &state.filled,
            &state.borrowed,
            &state.given,
        );
        let (window, receiver_reg, span) = (state.window, state.receiver_reg, state.span);
        let mut lent = Vec::new();
        let mut read_defaults = Vec::new();
        for (param, source) in resolution.args.iter().enumerate() {
            let slot = window + param as u32;
            if filled[param] {
                continue;
            }
            match source {
                ArgSource::Receiver | ArgSource::Given(_) if borrowed[param] => {
                    let src = match source {
                        ArgSource::Given(index) => given[*index as usize],
                        _ => receiver_reg.expect("receiver"),
                    };
                    self.copy_ownership(slot, src);
                    self.emit_pending(
                        Op::Load(slot, Operand::local(src, OperandMode::Borrow)),
                        span,
                        pending,
                    );
                    lent.push(slot);
                }
                ArgSource::Receiver => {
                    self.seat_call_arg(pending, slot, receiver_reg.expect("receiver"), false, span);
                }
                ArgSource::Given(index) => {
                    self.seat_call_arg(pending, slot, given[*index as usize], false, span);
                }
                ArgSource::Default(default) => {
                    let seat = DefaultSeat {
                        default: *default,
                        param,
                        slot,
                        copy,
                        span,
                    };
                    if let Some(owner) = self.seat_default(resolution.target, &seat, pending) {
                        lent.push(slot);
                        read_defaults.push(owner);
                    }
                }
            }
        }
        SeatedArguments {
            lent,
            read_defaults,
        }
    }

    fn writeback_table(
        &mut self,
        state: &CallState,
        mut writebacks: Vec<Writeback>,
        pending: &[CleanupDrop],
    ) -> u32 {
        let (expr, resolution) = (state.expr, &state.resolution);
        writebacks.sort_by_key(|entry| entry.param);
        for entry in &writebacks {
            let Place { root, path } = entry.source.place;
            if !self.program.paths[path as usize].is_empty() {
                self.emit_pending(Op::CheckPlace(root, path), entry.span, pending);
            }
        }
        for (ordinal, entry) in writebacks.iter_mut().enumerate() {
            entry.return_plan = self.writeback_plan(expr, ordinal as u32);
            let fact = resolution
                .inout_sources
                .iter()
                .find(|fact| fact.param == entry.param)
                .expect("a checked inout source");
            entry.source.mode = match fact.mode {
                InoutMode::Copy => OperandMode::Copy,
                InoutMode::Move => OperandMode::Move,
            };
        }
        self.program.push_writebacks(writebacks)
    }

    fn emit_call(
        &mut self,
        state: &CallState,
        writebacks: u32,
        copy: Option<FnId>,
        pending: &[CleanupDrop],
    ) {
        let (expr, window, dst, span) = (state.expr, state.window, state.dst, state.span);
        let resolution = &state.resolution;
        let count = resolution.args.len() as u32;
        let callee = match resolution.target {
            CallTarget::Fn(id) => Some(Callee::Fn(id)),
            CallTarget::Builtin(id) => Some(Callee::Builtin(id)),
            CallTarget::StructCtor(id) => Some(Callee::Struct(id)),
            CallTarget::StructUpdate(_) => unreachable!("an update writes into its base"),
            CallTarget::Variant(enumeration, index) => Some(Callee::Variant(enumeration, index)),
            CallTarget::Value => unreachable!("value calls are compiled separately"),
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => {
                let call = BoundCall {
                    dst,
                    window,
                    count,
                    writebacks,
                    span,
                };
                self.call_through_bound(call, interface, requirement, bound, pending);
                None
            }
        };
        if let Some(callee) = callee {
            let module = self.module();
            let passed = match self.tables(module).dictionaries.get(&expr) {
                Some(steps) => self.pass_dictionaries(window + count, steps, span, pending),
                None => 0,
            };
            let pc = self.emit_pending(
                Op::Call(dst, callee, window, count + passed, writebacks),
                span,
                pending,
            );
            if copy.is_some() {
                self.frame_mut().copy_calls.push(pc as u32);
            }
        }
    }

    fn finish_optional_call(&mut self, state: &CallState) {
        let (expr, dst, span, none_jump, read_temps) = (
            state.expr,
            state.dst,
            state.span,
            state.none_jump,
            state.read_temps,
        );
        self.rewrap_optional(expr, dst, span);
        let jump_end = self.emit(Op::Jump(0), span);
        if let Some((jump, owner)) = none_jump {
            let none_at = self.here();
            self.patch(jump, none_at);
            if let Some(owner) = owner {
                self.dispose_residue(owner, Vec::new(), span);
            }
            self.emit(Op::None(dst), span);
            if read_temps {
                self.complete_expr(expr, dst, span, false);
            }
        }
        let end = self.here();
        self.patch(jump_end, end);
    }

    fn seat_default(
        &mut self,
        target: CallTarget,
        seat: &DefaultSeat,
        pending: &mut Vec<CleanupDrop>,
    ) -> Option<Reg> {
        let DefaultSeat {
            default,
            param,
            slot,
            copy,
            span,
        } = *seat;
        let (callee_module, bounds_key) = match target {
            CallTarget::Fn(id) => {
                let info = self.checked.world.fn_info(id);
                (info.module, info.body)
            }
            _ => unreachable!("only named functions have default arguments"),
        };
        let body = self.default_body(callee_module, default, bounds_key, copy);
        let bounds = self
            .copy_bounds(copy)
            .unwrap_or(&self.tables(callee_module).bodies[&bounds_key].param_bounds);
        let ownership = self
            .tables(callee_module)
            .expr_tys
            .get(&default)
            .map_or(OwnershipClass::None, |ty| {
                self.ownership_class(callee_module, ty, bounds)
            });
        let scalar = self
            .tables(callee_module)
            .expr_tys
            .get(&default)
            .and_then(scalar_type);
        let read =
            ownership == OwnershipClass::Linear && self.checked.world.param_is_read(&target, param);
        let owner = if read { self.temp() } else { slot };
        self.note_ownership(owner, ownership);
        self.set_scalar_hint(owner, scalar);
        self.emit_pending(Op::CallDefault(owner, body), span, pending);
        if ownership == OwnershipClass::Linear {
            pending.insert(0, CleanupDrop::intact(owner));
        }
        if !read {
            return None;
        }
        self.copy_ownership(slot, owner);
        self.emit_pending(
            Op::Load(slot, Operand::local(owner, OperandMode::Borrow)),
            span,
            pending,
        );
        Some(owner)
    }
}
