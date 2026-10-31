use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::*;

struct CallState {
    expr: ExprId,
    module: ModuleId,
    res: crate::check::CallRes,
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
        self.res
            .args
            .iter()
            .position(want)
            .map(|param| (self.window + param as u32, param as u32))
    }
}

/// A call through an interface bound, with its arguments already seated.
struct BoundCall {
    dst: Reg,
    window: Reg,
    count: u32,
    table: u32,
    span: Span,
}

/// A dictionary being built: its conformance's index sits at `start`, and
/// the dictionaries for that conformance's own bounds follow it.
struct OpenDictionary {
    dst: Reg,
    start: Reg,
    size: u32,
    filled: u32,
}

impl<'checked> Compiler<'checked> {
    /// The `Err` a converting `try` returns: the operand's error moves into
    /// the conversion the checker chose, and its result is wrapped in `Err`.
    pub(super) fn convert_error(
        &mut self,
        expr: ExprId,
        operand: ExprId,
        value: Reg,
        span: Span,
    ) -> Reg {
        let module = self.module();
        let res = self.tables(module).call_res[&expr].clone();
        let bounds = self.frames.last().expect("a try body").param_bounds.clone();
        let Ty::Enum(_, parts) = &self.tables(module).expr_tys[&operand] else {
            unreachable!("a checked try operand is a Result")
        };
        let error_ty = parts[1].clone();
        let target_ty = match res.target {
            CallTarget::Fn(id) => {
                let args = self
                    .tables(module)
                    .call_type_args
                    .get(&expr)
                    .cloned()
                    .unwrap_or_default();
                self.checked.world.fn_info(id).ret.instantiate(&args)
            }
            CallTarget::Requirement { bound, .. } => {
                let lexical = self
                    .frame()
                    .lexical_fn
                    .expect("a requirement has a named lexical witness owner");
                self.checked.world.fn_info(lexical).witnesses[bound as usize].args[0].clone()
            }
            _ => unreachable!("a conversion calls a function"),
        };
        let window = self.temps(1 + self.dictionary_registers(res.target));
        let moved = self.ownership().linear_expr(operand);
        let error_ownership = self.ownership_class(module, &error_ty, &bounds);
        self.note_ownership(window, error_ownership);
        self.set_scalar_hint(window, scalar_type(&error_ty));
        self.emit_field(
            window,
            value,
            if moved {
                OperandMode::Move
            } else {
                OperandMode::Copy
            },
            0,
            span,
        );
        if moved {
            let plan = self.intern_plan(CleanupPlan {
                retiring: None,
                vacancies: Vec::new(),
                entries: vec![CleanupDrop {
                    slot: value,
                    moved: vec![vec![0]],
                }],
                kind: PlanKind::Scope,
            });
            let scratch = self.temp();
            self.emit(Op::Cleanup(scratch, plan), span);
        }
        let converted = self.temp();
        let target_ownership = self.ownership_class(module, &target_ty, &bounds);
        self.note_ownership(converted, target_ownership);
        self.set_scalar_hint(converted, scalar_type(&target_ty));
        let table = self.program.intern_writebacks(Vec::new());
        match res.target {
            CallTarget::Fn(id) => {
                let passed = match self.tables(module).dictionaries.get(&expr).cloned() {
                    Some(steps) => self.pass_dictionaries(window + 1, &steps, span, &[]),
                    None => 0,
                };
                let pc = self.emit_pending(
                    Op::Call(converted, Callee::Fn(id), window, 1 + passed, table),
                    span,
                    &[],
                );
                let from_copy = self
                    .frames
                    .last()
                    .expect("a try body")
                    .copy_variant
                    .is_some();
                if self.checked.copy_call(module, expr, from_copy) {
                    self.frame().copy_calls.push(pc as u32);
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
                    table,
                    span,
                };
                self.call_through_bound(call, interface, requirement, bound, &[]);
            }
            _ => unreachable!("a conversion calls a function"),
        }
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
            Op::Call(error, Callee::Variant(result, 1), wrapped, 1, table),
            span,
            &[],
        );
        error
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
            let count = args.len() as u32;
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    let start = this.temps(count);
                    let mut pending = this.call_plan(expr);
                    for (index, value) in values.into_iter().enumerate() {
                        this.seat_call_arg(&mut pending, start + index as u32, value, true, span);
                    }
                    this.emit_pending(
                        Op::Call(dst, Callee::Value(callee_reg), start, count, 0),
                        span,
                        &pending,
                    );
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
                let is_some = this.temp();
                this.emit(
                    Op::IsVariant(is_some, callee, this.checked.world.option, 0),
                    span,
                );
                none_jump = Some(this.emit(Op::JumpIfFalse(is_some, 0), span));
                let payload = this.temp();
                this.copy_ownership(payload, callee);
                this.emit_field(payload, callee, OperandMode::Borrow, 0, span);
                callee = payload;
            }
            let field = this.tables(module).field_res[&expr];
            let function = this.temp();
            this.note_ownership(function, OwnershipClass::Counted);
            this.emit_field(function, callee, OperandMode::Copy, field, span);
            let callee = function;
            let count = args.len() as u32;
            let expressions: Vec<_> = args.into_iter().map(|arg| arg.value).collect();
            this.expr_values(
                expressions.into_iter(),
                Vec::new(),
                Box::new(move |this, values| {
                    let start = this.temps(count);
                    let mut pending = this.call_plan(expr);
                    for (index, value) in values.into_iter().enumerate() {
                        this.seat_call_arg(&mut pending, start + index as u32, value, true, span);
                    }
                    this.emit_pending(
                        Op::Call(dst, Callee::Value(callee), start, count, 0),
                        span,
                        &pending,
                    );
                    if optional {
                        this.rewrap_optional(expr, dst, span);
                        let to_end = this.emit(Op::Jump(0), span);
                        let none_at = this.here();
                        this.patch(none_jump.expect("optional call has a jump"), none_at);
                        this.emit(Op::None(dst), span);
                        let end = this.here();
                        this.patch(to_end, end);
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
        let res = self.tables(module).call_res[&expr].clone();
        let mark = self.mark();
        let takes_receiver = res.args.iter().any(|s| matches!(s, ArgSource::Receiver));
        let first_inout = match res.target {
            CallTarget::Fn(id) => self
                .checked
                .world
                .fn_info(id)
                .params
                .first()
                .is_some_and(|p| p.inout),
            CallTarget::Builtin(id) => self.checked.world.builtin(id).first_inout,
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => self.checked.world.interface_info(interface).requirements[requirement as usize]
                .params
                .first()
                .is_some_and(|p| p.inout),
            _ => false,
        };
        let window = self.temps(res.args.len() as u32 + self.dictionary_registers(res.target));
        let filled = vec![false; res.args.len()];
        let borrowed = vec![false; res.args.len()];
        let given = Vec::with_capacity(args.len());
        let mut state = CallState {
            expr,
            module,
            res,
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
        if let Some(base) = receiver.filter(|_| takes_receiver) {
            let seat = state.seat(&|source| matches!(source, ArgSource::Receiver));
            if first_inout {
                let at = self.ast(module).expr(base).span;
                self.place_of(
                    base,
                    Box::new(move |this, (root, path)| {
                        let (_, param) = seat.expect("an inout receiver is a parameter");
                        state.filled[param as usize] = true;
                        let fact = state
                            .res
                            .inout_sources
                            .iter()
                            .find(|fact| fact.param == param)
                            .expect("checked inout receiver");
                        let ownership = this.ownership_class(
                            module,
                            &fact.ty,
                            &this.frames.last().expect("call body").param_bounds,
                        );
                        state.writebacks.push(Writeback {
                            param,
                            ownership,
                            source: Operand {
                                place: Place { root, path },
                                mode: OperandMode::Move,
                            },
                            span: at,
                            return_plan: 0,
                        });
                        this.call_arguments(state);
                    }),
                );
            } else if let Some((_, param)) = seat
                && self.read_borrows(&state.res.target, param, base)
            {
                state.borrowed[param as usize] = true;
                self.after_borrow(base, state, move |this, mut state, reg| {
                    if optional {
                        let option = this.checked.world.option;
                        let is_some = this.temp();
                        this.emit(Op::IsVariant(is_some, reg, option, 0), span);
                        state.none_jump =
                            Some((this.emit(Op::JumpIfFalse(is_some, 0), span), None));
                        let payload = this.temp();
                        this.copy_ownership(payload, reg);
                        this.emit_field(payload, reg, OperandMode::Borrow, 0, span);
                        state.receiver_reg = Some(payload);
                    } else {
                        state.receiver_reg = Some(reg);
                    }
                    this.call_arguments(state);
                });
            } else {
                self.after_temp(base, move |this, reg| {
                    if optional {
                        let option = this.checked.world.option;
                        let is_some = this.temp();
                        this.emit(Op::IsVariant(is_some, reg, option, 0), span);
                        let mode = this.source_mode(base);
                        state.none_jump = Some((
                            this.emit(Op::JumpIfFalse(is_some, 0), span),
                            (mode == OperandMode::Move).then_some(reg),
                        ));
                        let payload = this.temp();
                        let Ty::Enum(_, types) = &this.tables(module).expr_tys[&base] else {
                            unreachable!("checked optional receiver")
                        };
                        let ty = &types[0];
                        let ownership = this.ownership_class(
                            module,
                            ty,
                            &this
                                .frames
                                .last()
                                .expect("an optional receiver body")
                                .param_bounds,
                        );
                        let scalar = scalar_type(ty);
                        this.note_ownership(payload, ownership);
                        this.set_scalar_hint(payload, scalar);
                        this.emit_field(payload, reg, mode, 0, span);
                        if mode == OperandMode::Move {
                            this.dispose_residue(reg, vec![vec![0]], span);
                        }
                        this.move_into(reg, payload, span);
                    }
                    state.receiver_reg = Some(reg);
                    this.call_arguments(state);
                });
            }
        } else {
            self.call_arguments(state);
        }
    }

    /// The registers a call's window holds after its arguments: one per
    /// dictionary it passes.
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

    /// Builds the dictionaries a call passes into the registers from `first`
    /// on, and says how many there are. Each is a tuple of its conformance's
    /// index and the dictionaries for that conformance's own bounds.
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
                        Op::Load(
                            dst,
                            Operand {
                                place: Place { root, path: 0 },
                                mode: OperandMode::Copy,
                            },
                        ),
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

    /// Calls the implementation the dictionary for `bound` names: it compares
    /// the dictionary's conformance with each conformance to the interface,
    /// and passes the dictionaries for that conformance's own bounds after the
    /// arguments.
    fn call_through_bound(
        &mut self,
        call: BoundCall,
        interface: crate::check::types::InterfaceId,
        requirement: u32,
        bound: u32,
        pending: &[CleanupDrop],
    ) {
        let BoundCall {
            dst,
            window,
            count,
            table,
            span,
        } = call;
        let checked = self.checked;
        let world = &checked.world;
        let lexical = self
            .frame()
            .lexical_fn
            .expect("a requirement has a named lexical witness owner");
        let witness = &world.fn_info(lexical).witnesses[bound as usize];
        let mut substitution = witness.args.clone();
        substitution.push(Ty::Param(witness.param));
        let bounds = &self.frames.last().expect("a body").param_bounds;
        let erased: Vec<ParamDecl> = world.interface_info(interface).requirements
            [requirement as usize]
            .params
            .iter()
            .map(|param| ParamDecl {
                mode: if param.inout {
                    ParamMode::Inout
                } else if param.read {
                    ParamMode::Read
                } else {
                    ParamMode::ByValue
                },
                ownership: self.ownership_class(
                    self.module(),
                    &param.ty.instantiate(&substitution),
                    bounds,
                ),
            })
            .collect();
        let erased_return = world.interface_info(interface).requirements[requirement as usize]
            .ret
            .instantiate(&substitution);
        let returns = scalar_type(&erased_return);
        let return_ownership = self.ownership_class(self.module(), &erased_return, bounds);
        let arms: Vec<(ConformanceId, FnId, u32)> = world
            .conformances
            .iter()
            .enumerate()
            .filter(|(_, conformance)| conformance.interface == Some(interface))
            .map(|(index, conformance)| {
                let implementation = conformance.implementations[requirement as usize]
                    .expect("a conformance in a checked program implements every requirement");
                (
                    ConformanceId(index as u32),
                    implementation,
                    conformance.witnesses.len() as u32,
                )
            })
            .collect();
        if arms.is_empty() {
            let text = format!(
                "no type conforms to `{}`, so nothing reaches this call",
                world.interface_info(interface).name
            );
            let pool = self.program.intern_string(&text);
            let reg = self.temp();
            self.emit_pending(Op::Str(reg, pool), span, pending);
            self.emit_pending(Op::Panic(reg), span, pending);
            return;
        }
        let dictionary = self.temp();
        self.note_ownership(dictionary, OwnershipClass::Counted);
        let root = self.dictionary_root(bound);
        self.emit_pending(
            Op::Load(
                dictionary,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Copy,
                },
            ),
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
            .frame()
            .scalar_hints
            .get(dst as usize)
            .copied()
            .flatten();
        let mut ends = Vec::new();
        for (position, (id, implementation, size)) in arms.iter().copied().enumerate() {
            let next = if position + 1 < arms.len() {
                let wanted = self.temp();
                self.emit_pending(Op::Int(wanted, i64::from(id.0)), span, pending);
                let same = self.temp();
                self.emit_pending(Op::Eq(same, index, wanted), span, pending);
                Some(self.emit_pending(Op::JumpIfFalse(same, 0), span, pending))
            } else {
                None
            };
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
            self.program
                .dictionary_calls
                .push(crate::vm::code::DictionaryCallDecl {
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
                    table,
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

    fn call_arguments(&mut self, mut state: CallState) {
        if let Some((index, arg)) = state.args.next() {
            let module = state.module;
            if arg.is_ref {
                let at = self.ast(module).expr(arg.value).span;
                self.place_of(
                    arg.value,
                    Box::new(move |this, (root, path)| {
                        let index = index as u32;
                        let (slot, param) = state
                            .seat(&|source| matches!(source, ArgSource::Given(i) if *i == index))
                            .expect("a ref argument is a parameter");
                        state.filled[param as usize] = true;
                        let fact = state
                            .res
                            .inout_sources
                            .iter()
                            .find(|fact| fact.param == param)
                            .expect("checked inout argument");
                        let ownership = this.ownership_class(
                            module,
                            &fact.ty,
                            &this.frames.last().expect("call body").param_bounds,
                        );
                        state.writebacks.push(Writeback {
                            param,
                            ownership,
                            source: Operand {
                                place: Place { root, path },
                                mode: OperandMode::Move,
                            },
                            span: at,
                            return_plan: 0,
                        });
                        state.given.push(slot);
                        this.call_arguments(state);
                    }),
                );
                return;
            }
            let seat =
                state.seat(&|source| matches!(source, ArgSource::Given(i) if *i as usize == index));
            if let Some((_, param)) = seat
                && self.read_borrows(&state.res.target, param, arg.value)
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
            return;
        }
        self.finish_call(state);
    }

    /// Whether `param` is `read` and its argument linear, so the call borrows
    /// the argument and the caller keeps it.
    fn read_borrows(&self, target: &CallTarget, param: u32, arg: ExprId) -> bool {
        self.checked.world.param_is_read(target, param as usize)
            && self.ownership().linear_expr(arg)
    }

    /// Evaluates a borrowed argument: a place is borrowed where it stands, and
    /// anything else into the temporary the call cleans after it returns.
    fn after_borrow(
        &mut self,
        expr: ExprId,
        mut state: CallState,
        next: impl FnOnce(&mut Self, CallState, Reg) + 'checked,
    ) {
        if self.read_place(expr) {
            let span = self.ast(self.module()).expr(expr).span;
            let dst = self.temp();
            let module = self.module();
            let ty = &self.tables(module).expr_tys[&expr];
            let class = self.ownership_class(
                module,
                ty,
                &self.frames.last().expect("an argument body").param_bounds,
            );
            self.note_ownership(dst, class);
            self.place_of(
                expr,
                Box::new(move |this, (root, path)| {
                    this.emit(
                        Op::Load(
                            dst,
                            Operand {
                                place: Place { root, path },
                                mode: OperandMode::Borrow,
                            },
                        ),
                        span,
                    );
                    state.lent.push(dst);
                    next(this, state, dst);
                }),
            );
        } else {
            state.read_temps = true;
            self.after_temp(expr, move |this, reg| next(this, state, reg));
        }
    }

    fn dictionary_root(&mut self, bound: u32) -> Root {
        match self.frame().dictionaries {
            Some(first) => Root::Local(first + bound),
            None => Root::Capture(bound),
        }
    }

    fn finish_call(&mut self, state: CallState) {
        let CallState {
            expr,
            res,
            mark,
            window,
            optional,
            dst,
            span,
            mut writebacks,
            filled,
            receiver_reg,
            none_jump,
            given,
            borrowed,
            read_temps,
            mut lent,
            ..
        } = state;
        let mut pending = self.call_plan(expr);
        let mut read_defaults = Vec::new();
        let copy = match res.target {
            CallTarget::Fn(id)
                if self.checked.copy_call(
                    self.module(),
                    expr,
                    self.frames
                        .last()
                        .expect("a call body")
                        .copy_variant
                        .is_some(),
                ) =>
            {
                Some(id)
            }
            _ => None,
        };
        if let CallTarget::StructUpdate(_) = res.target {
            self.struct_update(expr, &res.args, &given, dst, &mut pending, span);
            self.release(mark);
            return;
        }
        for (param, source) in res.args.iter().enumerate() {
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
                        &pending,
                    );
                    lent.push(slot);
                }
                ArgSource::Receiver => {
                    self.seat_call_arg(
                        &mut pending,
                        slot,
                        receiver_reg.expect("receiver"),
                        false,
                        span,
                    );
                }
                ArgSource::Given(index) => {
                    self.seat_call_arg(&mut pending, slot, given[*index as usize], false, span);
                }
                ArgSource::Default(default) => {
                    let (callee_module, bounds_key) = match res.target {
                        CallTarget::Fn(id) => {
                            let info = self.checked.world.fn_info(id);
                            (info.module, info.body)
                        }
                        _ => unreachable!("only named functions have default arguments"),
                    };
                    let body = self.default_body(callee_module, *default, bounds_key, copy);
                    let bounds = self
                        .copy_bounds(copy)
                        .unwrap_or(&self.tables(callee_module).bodies[&bounds_key].param_bounds);
                    let ownership = self
                        .tables(callee_module)
                        .expr_tys
                        .get(default)
                        .map_or(OwnershipClass::None, |ty| {
                            self.ownership_class(callee_module, ty, bounds)
                        });
                    let scalar = self
                        .tables(callee_module)
                        .expr_tys
                        .get(default)
                        .and_then(scalar_type);
                    let read = ownership == OwnershipClass::Linear
                        && self.checked.world.param_is_read(&res.target, param);
                    let owner = if read { self.temp() } else { slot };
                    self.note_ownership(owner, ownership);
                    self.set_scalar_hint(owner, scalar);
                    self.emit_pending(Op::CallDefault(owner, body), span, &pending);
                    if ownership == OwnershipClass::Linear {
                        pending.insert(
                            0,
                            CleanupDrop {
                                slot: owner,
                                moved: Vec::new(),
                            },
                        );
                    }
                    if read {
                        self.copy_ownership(slot, owner);
                        self.emit_pending(
                            Op::Load(slot, Operand::local(owner, OperandMode::Borrow)),
                            span,
                            &pending,
                        );
                        lent.push(slot);
                        read_defaults.push(owner);
                    }
                }
            }
        }

        writebacks.sort_by_key(|entry| entry.param);
        for entry in &writebacks {
            let Place { root, path } = entry.source.place;
            if !self.program.paths[path as usize].is_empty() {
                self.emit_pending(Op::CheckPlace(root, path), entry.span, &pending);
            }
        }
        for (ordinal, entry) in writebacks.iter_mut().enumerate() {
            entry.return_plan = self.writeback_plan(expr, ordinal as u32);
            let fact = res
                .inout_sources
                .iter()
                .find(|fact| fact.param == entry.param)
                .expect("a checked inout source");
            entry.source.mode = match fact.mode {
                crate::check::InoutMode::Copy => OperandMode::Copy,
                crate::check::InoutMode::Move => OperandMode::Move,
            };
        }
        let table = self.program.intern_writebacks(writebacks);
        let count = res.args.len() as u32;
        let callee = match res.target {
            CallTarget::Fn(id) => Some(Callee::Fn(id)),
            CallTarget::Builtin(id) => Some(Callee::Builtin(id)),
            CallTarget::StructCtor(id) => Some(Callee::Struct(id)),
            CallTarget::StructUpdate(_) => unreachable!("an update writes into its base"),
            CallTarget::Variant(enm, index) => Some(Callee::Variant(enm, index)),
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
                    table,
                    span,
                };
                self.call_through_bound(call, interface, requirement, bound, &pending);
                None
            }
        };
        if let Some(callee) = callee {
            let module = self.module();
            let passed = match self.tables(module).dictionaries.get(&expr) {
                Some(steps) => self.pass_dictionaries(window + count, steps, span, &pending),
                None => 0,
            };
            let pc = self.emit_pending(
                Op::Call(dst, callee, window, count + passed, table),
                span,
                &pending,
            );
            if copy.is_some() {
                self.frame().copy_calls.push(pc as u32);
            }
        }

        for reg in lent {
            self.note_ownership(reg, OwnershipClass::None);
        }
        if read_temps || !read_defaults.is_empty() {
            let owners = read_defaults
                .into_iter()
                .rev()
                .map(|slot| CleanupDrop {
                    slot,
                    moved: Vec::new(),
                })
                .collect();
            self.complete_expr_with_owners(expr, dst, span, false, owners);
        }
        if optional {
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
        self.release(mark);
    }

    /// The base value becomes the result, and each replacement is written into
    /// it: storage nothing else holds is reused in place.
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
            let mode = if pending.iter().any(|drop| drop.slot == src) {
                OperandMode::Move
            } else {
                OperandMode::Copy
            };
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
}
