use super::*;

struct CallState {
    expr: ExprId,
    module: ModuleId,
    res: crate::check::CallRes,
    mark: u32,
    window: Reg,
    args: std::iter::Enumerate<std::vec::IntoIter<ast::Arg>>,
    direct_fn: Option<FnId>,
    optional: bool,
    dst: Reg,
    span: Span,
    writebacks: Vec<Writeback>,
    filled: Vec<bool>,
    receiver_reg: Option<Reg>,
    none_jump: Option<usize>,
    given: Vec<Reg>,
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

impl<'a> Compiler<'a> {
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
        self.after_temp(base, move |this, callee| {
            let mut none_jump = None;
            if optional {
                let is_some = this.temp();
                this.emit(
                    Op::IsVariant(is_some, callee, this.checked.world.option, 0),
                    span,
                );
                none_jump = Some(this.emit(Op::JumpIfFalse(is_some, 0), span));
                this.emit(Op::Project(callee, callee, 0), span);
            }
            let field = this.tables(module).field_res[&expr];
            this.emit(Op::Project(callee, callee, field), span);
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
                    this.abandon(span);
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
            _ => false,
        };
        let direct_fn = match res.target {
            CallTarget::Fn(id) => Some(id),
            _ => None,
        };
        let window = self.temps(res.args.len() as u32);
        let filled = vec![false; res.args.len()];
        let given = Vec::with_capacity(args.len());
        let mut state = CallState {
            expr,
            module,
            res,
            mark,
            window,
            args: args.into_iter().enumerate(),
            direct_fn,
            optional,
            dst,
            span,
            writebacks: Vec::new(),
            filled,
            receiver_reg: None,
            none_jump: None,
            given,
        };
        if let Some(base) = receiver.filter(|_| takes_receiver) {
            let seat = state.seat(&|source| matches!(source, ArgSource::Receiver));
            if first_inout {
                let at = self.ast(module).expr(base).span;
                self.place_of(
                    base,
                    Box::new(move |this, (root, path)| {
                        let (_, param) = seat.expect("an inout receiver is a parameter");
                        this.emit(Op::CheckPlace(root, path), at);
                        state.filled[param as usize] = true;
                        state.writebacks.push(Writeback {
                            param,
                            root,
                            path,
                            span: at,
                        });
                        this.call_arguments(state);
                    }),
                );
            } else {
                self.after_temp(base, move |this, reg| {
                    if optional {
                        let option = this.checked.world.option;
                        let is_some = this.temp();
                        this.emit(Op::IsVariant(is_some, reg, option, 0), span);
                        state.none_jump = Some(this.emit(Op::JumpIfFalse(is_some, 0), span));
                        this.emit(Op::Project(reg, reg, 0), span);
                    }
                    state.receiver_reg = Some(reg);
                    this.call_arguments(state);
                });
            }
        } else {
            self.call_arguments(state);
        }
    }

    fn call_arguments(&mut self, mut state: CallState) {
        while let Some((index, arg)) = state.args.next() {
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
                        this.emit(Op::CheckPlace(root, path), at);
                        state.filled[param as usize] = true;
                        state.writebacks.push(Writeback {
                            param,
                            root,
                            path,
                            span: at,
                        });
                        state.given.push(slot);
                        this.call_arguments(state);
                    }),
                );
                return;
            }
            let source = ArgSource::Given(index as u32);
            let param = state
                .res
                .args
                .iter()
                .position(|candidate| *candidate == source)
                .expect("a given argument fills one parameter");
            let borrow = state
                .direct_fn
                .filter(|id| !self.checked.world.fn_info(*id).params[param].inout)
                .and_then(|_| self.borrowable_local(arg.value));
            if let Some(root) = borrow {
                let reg = self.temp();
                self.emit(Op::Borrow(reg, root), self.ast(module).expr(arg.value).span);
                state.given.push(reg);
            } else {
                self.after_temp(arg.value, move |this, value| {
                    state.given.push(value);
                    this.call_arguments(state);
                });
                return;
            }
        }
        self.finish_call(state);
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
            writebacks,
            filled,
            receiver_reg,
            none_jump,
            given,
            ..
        } = state;
        let mut pending = self.call_plan(expr);
        for (param, source) in res.args.iter().enumerate() {
            let slot = window + param as u32;
            if filled[param] {
                continue;
            }
            match source {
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
                    let body = self.default_body(callee_module, *default, bounds_key);
                    let bounds = &self.tables(callee_module).bodies[&bounds_key].param_bounds;
                    let resource = self
                        .tables(callee_module)
                        .expr_tys
                        .get(default)
                        .is_some_and(|ty| {
                            self.checked.world.holds_resource_with_bounds(ty, bounds)
                        });
                    self.note_resource(slot, resource);
                    self.emit_pending(Op::CallDefault(slot, body), span, &pending);
                    if resource {
                        pending.insert(
                            0,
                            CleanupDrop {
                                slot,
                                moved: Vec::new(),
                            },
                        );
                    }
                }
            }
        }

        let callee = match res.target {
            CallTarget::Fn(id) => Callee::Fn(id),
            CallTarget::Builtin(id) => Callee::Builtin(id),
            CallTarget::StructCtor(id) => Callee::Struct(id),
            CallTarget::Variant(enm, index) => Callee::Variant(enm, index),
            CallTarget::Value => unreachable!("value calls are compiled separately"),
        };
        let table = self.program.intern_writebacks(writebacks);
        self.emit_pending(
            Op::Call(dst, callee, window, res.args.len() as u32, table),
            span,
            &pending,
        );

        if optional {
            self.rewrap_optional(expr, dst, span);
            let jump_end = self.emit(Op::Jump(0), span);
            if let Some(jump) = none_jump {
                let none_at = self.here();
                self.patch(jump, none_at);
                self.emit(Op::None(dst), span);
            }
            let end = self.here();
            self.patch(jump_end, end);
        }
        self.release(mark);
    }
}
