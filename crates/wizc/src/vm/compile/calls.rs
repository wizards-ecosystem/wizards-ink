use crate::ast::{self, ExprKind};
use crate::check::types::{InterfaceId, Ty};
use crate::check::world::{CleanupHold, Evidence};
use crate::check::{ArgSource, CallRes, CallTarget, InoutMode};
use wizir::code::{
    Binding, BoundCallDecl, Callee, CleanupDrop, CleanupPlan, DictionaryCallDecl,
    Mode as OperandMode, Op, Operand, OwnershipClass, ParamDecl, ParamMode, Place, Proj, Reg, Root,
    ScalarType, Shape, TypeId, Writeback,
};
use wizir::ids::{ExprId, Site};
use wizir::ids::{FnId, ModuleId};
use wizir::span::Span;

use super::{At, Compiler, intern_type, moved_or_copied, param_mode, scalar_type};

struct CallState {
    expr: ExprId,
    module: ModuleId,
    resolution: CallRes,
    mark: u32,
    window: Reg,
    args: std::iter::Enumerate<std::vec::IntoIter<ast::Arg>>,
    optional: bool,
    dst: Reg,
    at: At,
    /// Each writeback with the place expression it writes.
    writebacks: Vec<(ExprId, Writeback)>,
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
    expr: ExprId,
    dst: Reg,
    window: Reg,
    count: u32,
    writebacks: u32,
    at: At,
}

struct ErasedRequirement {
    params: Vec<ParamDecl>,
    /// The requirement's parameter types and result over its interface's arguments then Self.
    types: Vec<TypeId>,
    result: TypeId,
    returns: Option<ScalarType>,
    return_ownership: OwnershipClass,
}

#[derive(Clone, Copy)]
struct DictionaryArm {
    implementation: FnId,
    size: u32,
}

struct SeatedArguments {
    lent: Vec<Reg>,
    read_defaults: Vec<Reg>,
}

struct DefaultSeat {
    call: ExprId,
    default: ExprId,
    param: usize,
    slot: Reg,
    at: At,
}

/// A dictionary being built: its conformance's index at `start`, then its own bounds' dictionaries.
struct OpenDictionary {
    dst: Reg,
    conformance: u32,
    start: Reg,
    size: u32,
    filled: u32,
    expected: TypeId,
    children: Vec<TypeId>,
}

impl<'checked> Compiler<'checked> {
    /// The `Err` a converting `try` returns: the operand's error, converted as the checker chose, wrapped.
    pub(super) fn convert_error(
        &mut self,
        expr: ExprId,
        operand: ExprId,
        value: Reg,
        at: At,
    ) -> Reg {
        let module = self.module();
        let resolution = self.tables(module).call_resolutions[&expr].clone();
        let Ty::Enum(_, parts) = &self.tables(module).expr_tys[&operand] else {
            unreachable!("a checked try operand is a Result")
        };
        let error_ty = parts[1].clone();
        let target_ty = self.conversion_target_ty(expr, resolution.target);
        let window = self.temps(1 + self.dictionary_registers(resolution.target));
        self.move_error_into_window(operand, value, window, &error_ty, at);
        let converted = self.temp();
        let target_ownership = self.declare_value(converted, module, &target_ty);
        self.call_conversion(expr, resolution.target, converted, window, at);
        self.wrap_converted_error(converted, target_ownership, at)
    }

    pub(super) fn call_value(
        &mut self,
        expr: ExprId,
        callee: ExprId,
        args: Vec<ast::Arg>,
        dst: Reg,
        at: At,
    ) {
        let mark = self.mark();
        self.after_temp(callee, move |this, callee_reg| {
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    this.emit_value_call(expr, callee_reg, values, dst, at);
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
        at: At,
    ) {
        let module = self.module();
        let mark = self.mark();
        let receiver_hold = if self.binding_place(base) || self.owns_result(base) {
            CleanupHold::None
        } else {
            self.expr_ty(base).map_or(CleanupHold::None, |ty| {
                self.checked.world.cleanup_hold(&self.close(ty))
            })
        };
        if receiver_hold != CleanupHold::None {
            self.frame_mut().holds_channels |= receiver_hold == CleanupHold::Lexical;
        }
        let field = self.tables(module).field_resolutions[&expr];
        let call = move |this: &mut Self,
                         function,
                         pc,
                         receiver,
                         none_jump: Option<(usize, Option<Reg>)>| {
            let holder = if optional {
                this.optional_receiver_ty(base).clone()
            } else {
                this.expr_ty(base).cloned().unwrap_or(Ty::Error)
            };
            let holder = this.close(&holder).into_owned();
            if let Ty::Struct(id, args) = &holder {
                let checked = this.checked;
                let declared = &checked.world.structs[id.0 as usize].fields[field as usize].1;
                let ty = this.type_of(&declared.instantiate(args));
                this.narrow(pc, ty);
            }
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    this.emit_value_call(expr, function, values, dst, at);
                    if let Some(jump) = none_jump {
                        this.join_optional(expr, dst, jump, at);
                    }
                    let owners = (receiver_hold != CleanupHold::None)
                        .then(|| CleanupDrop::intact(receiver, false));
                    this.complete_expr_with_owners(
                        expr,
                        dst,
                        Site::Expr(expr),
                        false,
                        owners.into_iter().collect(),
                    );
                    this.release(mark);
                }),
            );
        };
        // A part of a linear place may have moved, so only the function itself is read from it.
        if !optional && self.source_mode(base) == OperandMode::Move && self.binding_place(base) {
            self.place_of(
                base,
                Box::new(move |this, (root, path)| {
                    let mut parts = this.program.paths[path as usize].clone();
                    parts.push(Proj::Field(field));
                    let path = this.intern_path(parts);
                    let function = this.temp();
                    this.note_ownership(function, OwnershipClass::Counted);
                    let held = Operand::at(root, path, OperandMode::Copy);
                    let pc = this.emit(Op::Load(function, held), at);
                    call(this, function, pc, function, None);
                }),
            );
            return;
        }
        self.after_read(base, move |this, mut callee| {
            let receiver = callee;
            let mut none_jump = None;
            if optional {
                none_jump = Some(this.jump_unless_some(callee, at));
                callee = this.borrow_payload(base, callee, at);
            }
            let function = this.temp();
            this.note_ownership(function, OwnershipClass::Counted);
            let pc = this.emit_field(function, callee, OperandMode::Copy, Proj::Field(field), at);
            call(this, function, pc, receiver, none_jump);
        });
    }

    pub(super) fn call(
        &mut self,
        expr: ExprId,
        receiver: Option<ExprId>,
        args: Vec<ast::Arg>,
        optional: bool,
        dst: Reg,
        at: At,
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
            at,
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
            self.owned_receiver(state, base, seat);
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

    pub(super) fn move_error_into_window(
        &mut self,
        operand: ExprId,
        value: Reg,
        window: Reg,
        error_ty: &Ty,
        at: At,
    ) {
        let module = self.module();
        let moved = self.frame_tables().linear_expr(operand);
        self.declare_value(window, module, error_ty);
        self.emit_field(
            window,
            value,
            moved_or_copied(moved),
            Proj::Payload(1, 0),
            at,
        );
        if moved && self.owns_residue(value) {
            let plan = self.intern_plan(CleanupPlan::scope(vec![CleanupDrop {
                moved: vec![vec![0]],
                ..self.owner(value)
            }]));
            let scratch = self.temp();
            self.emit(Op::Cleanup(scratch, plan), at);
        }
    }

    fn call_conversion(
        &mut self,
        expr: ExprId,
        target: CallTarget,
        converted: Reg,
        window: Reg,
        at: At,
    ) {
        match target {
            CallTarget::Fn(id) => {
                let passed = match self.dictionary_steps(expr) {
                    Some(steps) => {
                        let expected = self.dictionary_types_for_call(expr, id);
                        self.pass_dictionaries(window + 1, &steps, &expected, at, &[])
                    }
                    None => 0,
                };
                let function = self.callee_at(expr, id);
                self.emit_pending(
                    Op::Call(converted, Callee::Fn(function), window, 1 + passed, 0),
                    at,
                    &[],
                );
            }
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => {
                let call = BoundCall {
                    expr,
                    dst: converted,
                    window,
                    count: 1,
                    writebacks: 0,
                    at,
                };
                self.call_through_bound(call, interface, requirement, bound, &[]);
            }
            _ => unreachable!("a conversion calls a function"),
        }
    }

    pub(super) fn wrap_converted_error(
        &mut self,
        converted: Reg,
        target_ownership: OwnershipClass,
        at: At,
    ) -> Reg {
        let wrapped = self.temps(1);
        self.note_ownership(wrapped, target_ownership);
        self.emit(
            Op::Assign(wrapped, Operand::local(converted, OperandMode::Move)),
            at,
        );
        let error = self.temp();
        self.note_ownership(error, target_ownership.max(OwnershipClass::Counted));
        let result = self.checked.world.result;
        self.emit_pending(
            Op::Call(error, Callee::Variant(result, 1), wrapped, 1, 0),
            at,
            &[],
        );
        error
    }

    fn emit_value_call(&mut self, expr: ExprId, callee: Reg, values: Vec<Reg>, dst: Reg, at: At) {
        let count = values.len() as u32;
        let start = self.temps(count);
        let mut pending = self.pre_call_drops(expr);
        for (index, value) in values.into_iter().enumerate() {
            self.seat_call_arg(&mut pending, start + index as u32, value, true, at);
        }
        self.emit_pending(
            Op::Call(dst, Callee::Value(callee), start, count, 0),
            at,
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
            CallTarget::Builtin(id) => self.checked.world.builtin(id).written.first_inout,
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

    /// Evaluate an owned argument straight into its parameter, even when named arguments
    /// arrive out of order. A linear temporary already has a slot in the caller's unwind
    /// plans. Keep it there until all arguments succeed and seating transfers ownership.
    fn argument_register(&mut self, expr: ExprId, seat: Option<(Reg, u32)>) -> Reg {
        self.frame_tables()
            .linear_temp(expr)
            .or_else(|| seat.map(|(slot, _)| slot))
            .unwrap_or_else(|| self.temp())
    }

    fn call_arguments(&mut self, mut state: CallState) {
        let Some((index, arg)) = state.args.next() else {
            return self.finish_call(state);
        };
        if arg.by_ref {
            let place = arg.value;
            self.place_of(
                arg.value,
                Box::new(move |this, (root, path)| {
                    let index = index as u32;
                    let (slot, param) = state
                        .seat(
                            &|source| matches!(source, ArgSource::Given(given) if *given == index),
                        )
                        .expect("a ref argument is a parameter");
                    this.record_writeback(&mut state, param, (root, path), place);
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
        let value = self.argument_register(arg.value, seat);
        self.after_expr(arg.value, value, move |this| {
            state.given.push(value);
            this.call_arguments(state);
        });
    }

    fn inout_receiver(&mut self, mut state: CallState, base: ExprId, seat: Option<(Reg, u32)>) {
        self.place_of(
            base,
            Box::new(move |this, (root, path)| {
                let (_, param) = seat.expect("an inout receiver is a parameter");
                this.record_writeback(&mut state, param, (root, path), base);
                this.call_arguments(state);
            }),
        );
    }

    /// Whether `param` is `read` and its argument linear, so the call borrows and the caller keeps it.
    fn read_borrows(&self, target: &CallTarget, param: u32, arg: ExprId) -> bool {
        self.checked.world.param_is_read(target, param as usize)
            && self.frame_tables().linear_expr(arg)
    }

    fn borrowed_receiver(&mut self, state: CallState, base: ExprId) {
        let (optional, at) = (state.optional, state.at);
        self.after_borrow(base, state, move |this, mut state, reg| {
            if optional {
                state.none_jump = Some((this.jump_unless_some(reg, at), None));
                state.receiver_reg = Some(this.borrow_payload(base, reg, at));
            } else {
                state.receiver_reg = Some(reg);
            }
            this.call_arguments(state);
        });
    }

    fn owned_receiver(&mut self, mut state: CallState, base: ExprId, seat: Option<(Reg, u32)>) {
        let optional = state.optional;
        let reg = self.argument_register(base, seat);
        self.after_expr(base, reg, move |this| {
            if optional {
                this.take_optional_receiver(&mut state, base, reg);
            }
            state.receiver_reg = Some(reg);
            this.call_arguments(state);
        });
    }

    pub(super) fn dictionary_types_for_args(&mut self, function: FnId, args: &[Ty]) -> Vec<TypeId> {
        let witnesses = self.checked.world.fn_info(function).witnesses.clone();
        let arguments: Vec<TypeId> = args.iter().map(|ty| self.type_of(ty)).collect();
        let binding = Binding::of(&arguments);
        witnesses
            .iter()
            .map(|witness| {
                let (interface, parts) = super::witness_type(&mut self.program.types, witness);
                let template = self.program.types.intern(Shape::Dict(interface, parts));
                self.program
                    .types
                    .instantiate(template, &binding)
                    .expect("a call binds its witness types")
            })
            .collect()
    }

    fn dictionary_types_for_call(&mut self, expr: ExprId, function: FnId) -> Vec<TypeId> {
        let args = self
            .frame_tables()
            .call_type_args
            .get(&expr)
            .cloned()
            .unwrap_or_default();
        self.dictionary_types_for_args(function, &args)
    }

    /// The count of dictionaries seated from `first` on, each its conformance's index and its bounds'.
    fn pass_dictionaries(
        &mut self,
        first: Reg,
        steps: &[Evidence],
        expected: &[TypeId],
        at: At,
        pending: &[CleanupDrop],
    ) -> u32 {
        let mut open: Vec<OpenDictionary> = Vec::new();
        let mut passed = 0;
        for step in steps {
            let dst = match open.last() {
                Some(parent) => parent.start + parent.filled,
                None => first + passed,
            };
            let ty = match open.last() {
                Some(parent) => parent.children[parent.filled as usize],
                None => expected[passed as usize],
            };
            self.note_ownership(dst, OwnershipClass::Counted);
            match *step {
                Evidence::Bound(bound) => {
                    let root = self.dictionary_root(bound);
                    self.emit_pending(
                        Op::Load(dst, Operand::at(root, 0, OperandMode::Copy)),
                        at,
                        pending,
                    );
                }
                Evidence::Conformance(id) => {
                    let size = self.checked.world.conformance_info(id).witnesses.len() as u32;
                    let children = self.dictionary_children(id.0, ty);
                    if size > 0 {
                        let start = self.temps(size);
                        open.push(OpenDictionary {
                            dst,
                            conformance: id.0,
                            start,
                            size,
                            filled: 0,
                            expected: ty,
                            children,
                        });
                        continue;
                    }
                    let pc = self.emit_pending(Op::Dictionary(dst, id.0, dst, 0), at, pending);
                    self.narrow(pc, ty);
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
                let pc = self.emit_pending(
                    Op::Dictionary(done.dst, done.conformance, done.start, done.size),
                    at,
                    pending,
                );
                self.narrow(pc, done.expected);
            }
        }
        passed
    }

    fn dictionary_children(&mut self, id: u32, expected: TypeId) -> Vec<TypeId> {
        let declared = &self.program.conformances[id as usize];
        let interface = declared.interface.expect("evidence has an interface");
        let args = declared.args.clone();
        let witnesses = declared.witnesses.clone();
        let types = &mut self.program.types;
        let template = types.intern(Shape::Dict(interface, args));
        let mut binding = Binding::default();
        assert!(
            types.bind(template, expected, &mut binding),
            "evidence meets its dictionary type"
        );
        witnesses
            .into_iter()
            .map(|(interface, args)| {
                let template = types.intern(Shape::Dict(interface, args));
                types
                    .instantiate(template, &binding)
                    .expect("evidence binds its witnesses")
            })
            .collect()
    }

    /// A call of the implementation the `bound` dictionary names, its own dictionaries after the arguments.
    /// A requirement call in an instance: its implementation's instance, called directly.
    fn call_implementation(
        &mut self,
        call: BoundCall,
        function: FnId,
        steps: &[Evidence],
        expected: &[TypeId],
        pending: &[CleanupDrop],
    ) {
        let BoundCall {
            dst,
            window,
            count,
            writebacks,
            at,
            ..
        } = call;
        let passed = self.pass_dictionaries(window + count, steps, expected, at, pending);
        self.emit_pending(
            Op::Call(
                dst,
                Callee::Fn(function),
                window,
                count + passed,
                writebacks,
            ),
            at,
            pending,
        );
    }

    fn call_through_bound(
        &mut self,
        call: BoundCall,
        interface: InterfaceId,
        requirement: u32,
        bound: u32,
        pending: &[CleanupDrop],
    ) {
        let BoundCall { expr, dst, at, .. } = call;
        if let Some((function, steps, expected)) = self.requirement_target(expr) {
            return self.call_implementation(call, function, &steps, &expected, pending);
        }
        let erased = self.erased_requirement(interface, requirement, bound);
        let arms = self.conformance_arms(interface, requirement);
        if arms.is_empty() {
            return self.panic_without_conformance(interface, at, pending);
        }
        let dictionary = self.temp();
        self.note_ownership(dictionary, OwnershipClass::Counted);
        let root = self.dictionary_root(bound);
        self.emit_pending(
            Op::Load(dictionary, Operand::at(root, 0, OperandMode::Copy)),
            at,
            pending,
        );
        let hint = self
            .frame_mut()
            .scalar_hints
            .get(dst as usize)
            .copied()
            .flatten();
        let target = if hint.flatten() == erased.returns {
            if let Some(hint) = hint {
                self.set_scalar_hint(dst, hint);
            }
            dst
        } else {
            let result = self.temp();
            self.set_scalar_hint(result, erased.returns);
            result
        };
        self.note_ownership(target, erased.return_ownership);
        let discovered = self.targets_at(expr).map(<[_]>::to_vec);
        let arms = arms
            .iter()
            .enumerate()
            .map(|(index, arm)| {
                let declaration = self.program.dictionary_calls.len() as u32;
                let function = match &discovered {
                    Some(targets) => self.instance_function(targets[index]),
                    None => self.function(arm.implementation),
                };
                self.program.dictionary_calls.push(DictionaryCallDecl {
                    function,
                    params: erased
                        .params
                        .iter()
                        .copied()
                        .chain((0..arm.size).map(|_| ParamDecl {
                            mode: ParamMode::ByValue,
                            ownership: OwnershipClass::Counted,
                        }))
                        .collect(),
                });
                declaration
            })
            .collect();
        let site = self.program.bound_calls.len() as u32;
        self.program.bound_calls.push(BoundCallDecl {
            params: erased.params,
            interface: interface.0,
            types: erased.types,
            result: erased.result,
            arms,
        });
        let BoundCall {
            window,
            count,
            writebacks,
            ..
        } = call;
        self.emit_pending(
            Op::Call(
                target,
                Callee::Bound(dictionary, site),
                window,
                count,
                writebacks,
            ),
            at,
            pending,
        );
        if target != dst {
            self.emit(
                Op::Assign(dst, Operand::local(target, OperandMode::Move)),
                at,
            );
        }
    }

    fn finish_call(&mut self, mut state: CallState) {
        let (expr, mark, dst, at, read_temps) = (
            state.expr,
            state.mark,
            state.dst,
            state.at,
            state.read_temps,
        );
        let mut pending = self.pre_call_drops(expr);
        if let CallTarget::StructUpdate(_) = state.resolution.target {
            self.struct_update(
                expr,
                &state.resolution.args,
                &state.given,
                dst,
                &mut pending,
                at,
            );
            self.release(mark);
            return;
        }
        let seated = self.seat_arguments(&state, &mut pending);
        let writebacks = std::mem::take(&mut state.writebacks);
        let writebacks = self.writeback_table(&state, writebacks, &pending);
        // An optional call writes its payload, whose type is not the optional result's.
        let payload = self.optional_payload(&state);
        if let Some(payload) = payload {
            state.dst = payload;
        }
        self.emit_call(&state, writebacks, &pending);
        for &reg in state.lent.iter().chain(&seated.lent) {
            self.note_ownership(reg, OwnershipClass::None);
        }
        if read_temps || !seated.read_defaults.is_empty() {
            let owners = seated
                .read_defaults
                .into_iter()
                .rev()
                .map(|reg| self.owner(reg))
                .collect();
            self.complete_expr_with_owners(expr, state.dst, Site::Expr(expr), false, owners);
        }
        state.dst = dst;
        if state.optional {
            self.finish_optional_call(&state, payload.unwrap_or(dst));
        }
        self.release(mark);
    }

    fn record_writeback(
        &mut self,
        state: &mut CallState,
        param: u32,
        (root, path): (Root, u32),
        place: ExprId,
    ) {
        if self.inside_resource(place) {
            self.frame_mut().closed_places.push(Place { root, path });
        }
        state.filled[param as usize] = true;
        let fact = state
            .resolution
            .inout_sources
            .iter()
            .find(|fact| fact.param == param)
            .expect("a checked inout source");
        let ownership = self.ownership_class(state.module, &fact.ty, &self.frame().param_bounds);
        if self.checked.world.cleanup_hold(&self.close(&fact.ty)) != CleanupHold::None {
            self.frame_mut().channel_places.push(Place { root, path });
        }
        let writeback = Writeback {
            param,
            ownership,
            source: Operand::at(root, path, OperandMode::Move),
            span: self.ast(state.module).expr(place).span,
            return_plan: 0,
        };
        state.writebacks.push((place, writeback));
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
        let (module, at) = (state.module, state.at);
        let mode = self.source_mode(base);
        let jump = self.jump_unless_some(reg, at);
        state.none_jump = Some((jump, (mode == OperandMode::Move).then_some(reg)));
        let payload = self.temp();
        let ty = self.optional_receiver_ty(base);
        let ownership = self.declare_value(payload, module, ty);
        let pc = self.emit_field(payload, reg, mode, Proj::Payload(0, 0), at);
        if mode == OperandMode::Copy
            && !ownership.is_linear()
            && self.checked.world.cleanup_hold(&self.close(ty)) != CleanupHold::None
        {
            self.frame_mut().held_temps.push((pc, payload));
        }
        if mode == OperandMode::Move {
            self.dispose_residue(reg, vec![vec![0]], at);
        }
        self.move_into(reg, payload, at);
    }

    fn dictionary_root(&mut self, bound: u32) -> Root {
        match self.frame_mut().dictionaries {
            Some(first) => Root::Local(first + bound),
            None => Root::Capture(bound),
        }
    }

    fn erased_requirement(
        &mut self,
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
        let requirement = &world.interface_info(interface).requirements[requirement as usize];
        let types = requirement
            .params
            .iter()
            .map(|param| intern_type(&mut self.program.types, &param.ty))
            .collect();
        let result = intern_type(&mut self.program.types, &requirement.return_type);
        ErasedRequirement {
            params,
            types,
            result,
            returns,
            return_ownership,
        }
    }

    fn conformance_arms(&self, interface: InterfaceId, requirement: u32) -> Vec<DictionaryArm> {
        self.checked
            .world
            .conformances
            .iter()
            .filter(|conformance| conformance.interface == Some(interface))
            .map(|conformance| {
                let implementation = conformance.implementations[requirement as usize]
                    .expect("a conformance in a checked program implements every requirement");
                DictionaryArm {
                    implementation,
                    size: conformance.witnesses.len() as u32,
                }
            })
            .collect()
    }

    fn panic_without_conformance(
        &mut self,
        interface: InterfaceId,
        at: At,
        pending: &[CleanupDrop],
    ) {
        let world = &self.checked.world;
        let text = format!(
            "no type conforms to `{}`, so nothing reaches this call",
            world.interface_info(interface).name
        );
        let pool = self.program.intern_string(&text);
        let reg = self.temp();
        self.emit_pending(Op::Str(reg, pool), at, pending);
        self.emit_pending(Op::Panic(reg), at, pending);
    }

    /// The base becomes the result and each replacement is written in: unshared storage is reused.
    fn struct_update(
        &mut self,
        expr: ExprId,
        sources: &[ArgSource],
        given: &[Reg],
        dst: Reg,
        pending: &mut [CleanupDrop],
        at: At,
    ) {
        let module = self.module();
        let args = match &self.ast(module).expr(expr).kind {
            ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } => args.clone(),
            _ => unreachable!("an update is a call"),
        };
        self.seat_call_arg(pending, dst, given[0], true, at);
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
            let at = At::position(Span::new(
                arg.label
                    .as_ref()
                    .map_or(end.start, |label| label.span.start),
                end.end,
            ));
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
        pending: &mut Vec<CleanupDrop>,
    ) -> SeatedArguments {
        let (resolution, filled, borrowed, given) = (
            &state.resolution,
            &state.filled,
            &state.borrowed,
            &state.given,
        );
        let (window, receiver_reg, at) = (state.window, state.receiver_reg, state.at);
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
                        at,
                        pending,
                    );
                    lent.push(slot);
                }
                ArgSource::Receiver => {
                    self.seat_call_arg(pending, slot, receiver_reg.expect("receiver"), false, at);
                }
                ArgSource::Given(index) => {
                    self.seat_call_arg(pending, slot, given[*index as usize], false, at);
                }
                ArgSource::Default(default) => {
                    let seat = DefaultSeat {
                        call: state.expr,
                        default: *default,
                        param,
                        slot,
                        at,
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
        mut writebacks: Vec<(ExprId, Writeback)>,
        pending: &[CleanupDrop],
    ) -> u32 {
        let (expr, resolution) = (state.expr, &state.resolution);
        writebacks.sort_by_key(|(_, entry)| entry.param);
        for (place, entry) in &writebacks {
            let Place { root, path } = entry.source.place;
            if !self.program.paths[path as usize].is_empty() {
                let at = self.at_expr(*place);
                self.emit_pending(Op::CheckPlace(root, path), at, pending);
            }
        }
        let mut writebacks: Vec<Writeback> =
            writebacks.into_iter().map(|(_, entry)| entry).collect();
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

    fn emit_call(&mut self, state: &CallState, writebacks: u32, pending: &[CleanupDrop]) {
        let (expr, window, dst, at) = (state.expr, state.window, state.dst, state.at);
        let resolution = &state.resolution;
        let count = resolution.args.len() as u32;
        let callee = match resolution.target {
            CallTarget::Fn(id) => Some(Callee::Fn(self.callee_at(expr, id))),
            CallTarget::Builtin(id) => Some(Callee::Builtin(self.builtin(id))),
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
                    expr,
                    dst,
                    window,
                    count,
                    writebacks,
                    at,
                };
                self.call_through_bound(call, interface, requirement, bound, pending);
                None
            }
        };
        if let Some(callee) = callee {
            let passed = match self.dictionary_steps(expr) {
                Some(steps) => {
                    let CallTarget::Fn(id) = resolution.target else {
                        unreachable!("only a named function passes dictionaries")
                    };
                    let expected = self.dictionary_types_for_call(expr, id);
                    self.pass_dictionaries(window + count, &steps, &expected, at, pending)
                }
                None => 0,
            };
            self.emit_pending(
                Op::Call(dst, callee, window, count + passed, writebacks),
                at,
                pending,
            );
        }
    }

    /// A register of the payload's type for an optional call that wraps its result.
    fn optional_payload(&mut self, state: &CallState) -> Option<Reg> {
        if !state.optional || self.flattens(state.expr) {
            return None;
        }
        let Some(Ty::Enum(_, parts)) = self.expr_ty(state.expr) else {
            unreachable!("a checked optional call is an Option")
        };
        let payload = self.temp();
        self.declare_value(payload, state.module, &parts[0]);
        Some(payload)
    }

    fn finish_optional_call(&mut self, state: &CallState, payload: Reg) {
        let (expr, dst, at, none_jump, read_temps) = (
            state.expr,
            state.dst,
            state.at,
            state.none_jump,
            state.read_temps,
        );
        self.rewrap_optional(expr, dst, payload, at);
        let jump_end = self.emit(Op::Jump(0), at);
        if let Some((jump, owner)) = none_jump {
            let none_at = self.here();
            self.patch(jump, none_at);
            if let Some(owner) = owner {
                self.dispose_residue(owner, Vec::new(), at);
            }
            self.emit(Op::None(dst), at);
            if read_temps {
                self.complete_expr(expr, dst, Site::Expr(expr), false);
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
            call,
            default,
            param,
            slot,
            at,
        } = *seat;
        let (callee_module, bounds_key) = match target {
            CallTarget::Fn(id) => {
                let info = self.checked.world.fn_info(id);
                (info.module, info.body)
            }
            _ => unreachable!("only named functions have default arguments"),
        };
        // The default runs in its callee's instance, so its type is read at the callee's arguments.
        let instancing = match self.targets_at(call).map(|targets| targets[0]) {
            Some(callee) => self.instancing_of(callee),
            None => self.instancing.clone(),
        };
        let default_ty =
            self.tables(callee_module)
                .expr_tys
                .get(&default)
                .map(|ty| match &instancing.theta {
                    Some(theta) if !theta.is_empty() => ty.instantiate(theta),
                    _ => ty.clone(),
                });
        let body = self.default_body(callee_module, default, bounds_key, instancing);
        let bounds = &self.tables(callee_module).bodies[&bounds_key].param_bounds;
        let ownership = default_ty.as_ref().map_or(OwnershipClass::None, |ty| {
            self.ownership_of_closed(callee_module, ty, bounds)
        });
        let scalar = default_ty.as_ref().and_then(scalar_type);
        let read = ownership.is_linear() && self.checked.world.param_is_read(&target, param);
        let owner = if read { self.temp() } else { slot };
        self.note_ownership(owner, ownership);
        self.set_scalar_hint(owner, scalar);
        let pc = self.emit_pending(Op::CallDefault(owner, body), at, pending);
        // A generic default's result is the callee's parameter type at this call's arguments.
        if let Some(ty) = &default_ty {
            let args = self
                .frame_tables()
                .call_type_args
                .get(&call)
                .cloned()
                .unwrap_or_default();
            let instance = if args.is_empty() {
                ty.clone()
            } else {
                ty.instantiate(&args)
            };
            let instance = self.type_of(&instance);
            self.narrow(pc, instance);
        }
        if ownership.is_linear() {
            pending.insert(0, self.owner(owner));
        }
        if !read {
            return None;
        }
        self.copy_ownership(slot, owner);
        self.emit_pending(
            Op::Load(slot, Operand::local(owner, OperandMode::Borrow)),
            at,
            pending,
        );
        Some(owner)
    }
}
