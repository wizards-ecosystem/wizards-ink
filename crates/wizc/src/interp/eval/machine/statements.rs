use crate::ast::{self, ExprId, PatId};
use crate::check::types::ModuleId;
use crate::check::{NameRes, PatRes};
use crate::interp::eval::{Flow, Place, PlaceValue, Proj, Signal, Slot};
use crate::interp::value::{Value, iter_advance, iter_element, iter_len, take_iter_element};
use crate::span::Span;

use super::{
    Action, AfterCleanup, Bound, Cont, LoopState, Machine, PlaceState, PlaceStep, Resume,
    TupleTarget,
};

impl Machine<'_, '_> {
    pub(super) fn resume_place(&mut self, cont: Cont, place: Place) -> Action {
        match cont {
            Cont::AssignPlace {
                op,
                value,
                module,
                span,
            } => {
                let held = match op {
                    Some(op) => match self.read_place(&place) {
                        Ok(value) => Some((op, value)),
                        Err(signal) => return Action::Signal(*signal),
                    },
                    None => None,
                };
                self.conts.push(Cont::AssignValue {
                    place,
                    source: value,
                    held,
                    module,
                    span,
                });
                Action::Eval(value)
            }
            Cont::TupleAssignPlace {
                targets,
                mut value,
                mut next,
                source,
                span,
            } => {
                let transferred =
                    self.swap_tuple_part(source, &mut value, &targets[next].path, Value::unit());
                if let Err((signal, transferred)) = self.write_place(&place, transferred) {
                    let displaced =
                        self.swap_tuple_part(source, &mut value, &targets[next].path, transferred);
                    debug_assert!(matches!(displaced, Value::Unit));
                    return Action::Signal(*signal);
                }
                next += 1;
                if next == targets.len() {
                    self.start_cleanup(span, AfterCleanup::Value(Value::unit()))
                } else {
                    let target = targets[next].expr;
                    self.conts.push(Cont::TupleAssignPlace {
                        targets,
                        value,
                        next,
                        source,
                        span,
                    });
                    Action::EvalPlace(target)
                }
            }
            Cont::ReceiverPlace(mut state) => {
                if let Err(signal) = self.read_place(&place) {
                    return Action::Signal(*signal);
                }
                state.receiver_place = Some(place);
                self.next_arg(state)
            }
            Cont::ArgPlace(mut state) => {
                if let Err(signal) = self.read_place(&place) {
                    return Action::Signal(*signal);
                }
                let index = state.next_arg - 1;
                state.given_places[index] = Some(place);
                self.next_arg(state)
            }
            Cont::ReceiverRead(mut state) => {
                let value = match self.read_place(&place) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                state.receiver_evaluated = true;
                state.receiver_value = Some(if state.optional {
                    match self.interp.expect_option(value) {
                        Some(value) => value,
                        None => return Action::Value(self.interp.none_value()),
                    }
                } else {
                    value
                });
                self.next_arg(state)
            }
            Cont::ArgRead(mut state) => {
                let value = match self.read_place(&place) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                let index = state.next_arg - 1;
                state.given_values[index] = Some(value);
                self.next_arg(state)
            }
            Cont::InoutIterStart { pat, body } => self.start_inout_iter(place, pat, body),
            _ => unreachable!("value continuation received a place"),
        }
    }
}

impl Machine<'_, '_> {
    pub(super) fn flatten_tuple_targets(&self, targets: &[ExprId]) -> Vec<TupleTarget> {
        fn collect(
            machine: &Machine<'_, '_>,
            targets: &[ExprId],
            path: &mut Vec<u32>,
            flattened: &mut Vec<TupleTarget>,
        ) {
            let module = machine.module();
            for (index, target) in targets.iter().enumerate() {
                path.push(index as u32);
                match machine.interp.ast(module).expr(*target).kind.clone() {
                    ast::ExprKind::Tuple(nested) => collect(machine, &nested, path, flattened),
                    _ => flattened.push(TupleTarget {
                        expr: *target,
                        path: path.clone(),
                    }),
                }
                path.pop();
            }
        }

        let mut flattened = Vec::new();
        collect(self, targets, &mut Vec::new(), &mut flattened);
        flattened
    }

    pub(super) fn clear_tuple_target_aliases(&mut self, targets: &[ExprId]) {
        let module = self.module();
        for target in targets {
            if let ast::ExprKind::Tuple(nested) = self.interp.ast(module).expr(*target).kind.clone()
            {
                self.clear_tuple_target_aliases(&nested);
                continue;
            }
            if !self.ownership().linear_expr(*target) {
                continue;
            }
            let place = self
                .static_place(*target)
                .expect("a checked linear assignment target is static");
            let Ok(stale) = self.take_place(&place) else {
                unreachable!("a static assignment target cannot trap")
            };
            drop(stale);
        }
    }

    pub(super) fn next_match(
        &mut self,
        value: Value,
        arms: Vec<ast::MatchArm>,
        mut next: usize,
    ) -> Action {
        while next < arms.len() {
            let arm = arms[next].clone();
            next += 1;
            let matches = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.initialize_wildcards(frame, arm.pat);
                self.interp.match_pattern(frame, arm.pat, &value)
            };
            if !matches {
                continue;
            }
            if let Some(guard) = arm.guard {
                self.conts.push(Cont::MatchGuard {
                    value,
                    arms,
                    next,
                    body: arm.body,
                });
                return Action::Eval(guard);
            }
            let span = self.interp.ast(self.module()).pat(arm.pat).span;
            let leaves = {
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.pattern_leaves(frame, arm.pat, &value)
            };
            return self.after_bindings(vec![(leaves, span)], Resume::Scoped(arm.body));
        }
        unreachable!("exhaustiveness was proven at check time")
    }

    /// Closes what each binding discards, binding by binding, then runs `then`.
    pub(super) fn after_bindings(&mut self, bound: Vec<Bound>, then: Resume) -> Action {
        self.conts.push(Cont::Resume(then));
        for (leaves, span) in bound.into_iter().rev() {
            self.conts.push(Cont::Resume(Resume::Cleanup(span)));
            self.conts.push(Cont::Resume(Resume::Leaves(leaves, span)));
        }
        Action::Value(Value::unit())
    }

    pub(super) fn scoped_expr(&mut self, expr: ExprId) -> Action {
        if !matches!(
            self.interp.ast(self.module()).expr(expr).kind,
            ast::ExprKind::Block(_)
        ) {
            self.conts.push(Cont::ScopeEnd(
                self.interp.ast(self.module()).expr(expr).span,
            ));
        }
        Action::Eval(expr)
    }

    pub(super) fn start_iter(
        &mut self,
        value: Value,
        pat: PatId,
        body: ExprId,
        span: Span,
        slot: u32,
        linear: bool,
    ) -> Action {
        if let Value::Struct { id, fields } = &value
            && *id == self.interp.world().range
        {
            let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                (&fields[0], &fields[1], &fields[2])
            else {
                unreachable!("Range fields survived checking")
            };
            return self.next_loop(LoopState::Range {
                pat,
                body,
                next: *start,
                end: *end,
                inclusive: *inclusive,
            });
        }
        let len = iter_len(&value);
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.write_slot(frame, slot, value);
        self.next_loop(LoopState::Items {
            pat,
            body,
            span,
            slot,
            next: 0,
            len,
            linear,
        })
    }

    pub(super) fn commit_inout(&mut self, state: &LoopState) -> Result<(), (Box<Signal>, Value)> {
        let LoopState::InoutItems {
            place,
            binder,
            next,
            ..
        } = state
        else {
            return Ok(());
        };
        let index = next
            .checked_sub(1)
            .expect("an active mutating iteration has an element");
        let mut element = place.clone();
        element.projs.push(Proj::ListIdx(
            i64::try_from(index).expect("a List index fits in Int"),
        ));
        let binding = Place {
            root: NameRes::Local(*binder),
            projs: Vec::new(),
            span: place.span,
        };
        let Ok(value) = self.take_place(&binding) else {
            unreachable!("a mutating iteration binder is a local place")
        };
        self.write_place(&element, value)
    }

    pub(super) fn assertion_failed(
        &self,
        module: ModuleId,
        span: Span,
        text: impl Into<String>,
    ) -> Action {
        Action::Signal(*self.interp.panic_at(module, span, text))
    }

    fn static_place(&self, expr: ExprId) -> Option<Place> {
        let module = self.module();
        let span = self.interp.ast(module).expr(expr).span;
        let mut fields = Vec::new();
        let mut current = expr;
        let root = loop {
            match self.interp.ast(module).expr(current).kind.clone() {
                ast::ExprKind::Name(_) => {
                    break self.interp.tables(module).name_resolutions[&current];
                }
                ast::ExprKind::Field { base, .. } => {
                    fields.push(self.interp.tables(module).field_resolutions[&current]);
                    current = base;
                }
                _ => return None,
            }
        };
        fields.reverse();
        Some(Place {
            root,
            projs: fields.into_iter().map(Proj::Field).collect(),
            span,
        })
    }

    fn swap_tuple_part(
        &mut self,
        source: ExprId,
        local: &mut Option<Value>,
        path: &[u32],
        value: Value,
    ) -> Value {
        if let Some(local) = local {
            return Self::swap_tuple_path(local, path, value);
        }
        let slot = self
            .ownership()
            .linear_temp(source)
            .expect("a moved tuple source has a temporary");
        let frame = self.frames.last_mut().expect("active frame");
        let mut tuple = self.interp.take_slot(frame, slot);
        let previous = Self::swap_tuple_path(&mut tuple, path, value);
        self.interp.write_slot(frame, slot, tuple);
        previous
    }

    fn swap_tuple_path(target: &mut Value, path: &[u32], value: Value) -> Value {
        let Some((field, rest)) = path.split_first() else {
            return std::mem::replace(target, value);
        };
        let Value::Tuple(parts) = target else {
            unreachable!("a tuple assignment temporary holds its checked tuple")
        };
        Self::swap_tuple_path(&mut parts.make_mut()[*field as usize], rest, value)
    }

    fn start_inout_iter(&mut self, place: Place, pat: PatId, body: ExprId) -> Action {
        let len = match self
            .interp
            .with_place(self.frame(), &place, |value| match value {
                PlaceValue::Value(Value::List(items)) => items.len(),
                PlaceValue::Window(_, start, end) => end - start,
                _ => unreachable!("mutating iteration over a non-List survived checking"),
            }) {
            Ok(len) => len,
            Err(signal) => return Action::Signal(*signal),
        };
        let module = self.module();
        let Some(PatRes::Binding(binder)) =
            self.interp.tables(module).pattern_resolutions.get(&pat)
        else {
            unreachable!("a mutating iteration binder survived checking without one slot")
        };
        self.next_loop(LoopState::InoutItems {
            pat,
            body,
            place,
            binder: *binder,
            next: 0,
            len,
        })
    }
}

impl Machine<'_, '_> {
    pub(super) fn next_block(&mut self, block: ast::Block, next: usize, span: Span) -> Action {
        if next < block.statements.len() {
            let statement = block.statements[next].clone();
            self.conts.push(Cont::Block {
                block,
                next: next + 1,
                span,
            });
            return self.start_statement(statement);
        }
        match block.tail {
            Some(tail) => {
                self.conts.push(Cont::ScopeEnd(span));
                Action::Eval(tail)
            }
            None => self.start_cleanup(span, AfterCleanup::Value(Value::unit())),
        }
    }

    pub(super) fn next_loop(&mut self, mut state: LoopState) -> Action {
        match &mut state {
            LoopState::InoutItems {
                pat,
                body,
                place,
                next,
                len,
                ..
            } => {
                if *next == *len {
                    return Action::Value(Value::unit());
                }
                let mut element = place.clone();
                element.projs.push(Proj::ListIdx(
                    i64::try_from(*next).expect("a List index fits in Int"),
                ));
                let value = match self.take_place(&element) {
                    Ok(value) => value,
                    Err(signal) => return Action::Signal(*signal),
                };
                let (pat, body) = (*pat, *body);
                *next += 1;
                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::Items {
                pat,
                body,
                span,
                slot,
                next,
                len,
                linear,
            } => {
                if *next == *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
                }
                let frame = self.frames.last_mut().expect("active frame");
                // A map's positions are physical, so the cursor steps past tombstones ([ADR-0095]).
                let at = match &frame.slots[*slot as usize] {
                    Slot::Direct(value) => iter_advance(value, *next),
                    Slot::Cell(cell) => iter_advance(&cell.borrow(), *next),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                if at >= *len {
                    return self.start_cleanup(*span, AfterCleanup::Value(Value::unit()));
                }
                let (pat, body, slot, linear) = (*pat, *body, *slot, *linear);
                *next = at + 1;
                let frame = self.frames.last_mut().expect("active frame");
                let value = match &mut frame.slots[slot as usize] {
                    Slot::Direct(value) if linear => take_iter_element(value, at),
                    Slot::Direct(value) => iter_element(value, at),
                    Slot::Cell(cell) if linear => take_iter_element(&mut cell.borrow_mut(), at),
                    Slot::Cell(cell) => iter_element(&cell.borrow(), at),
                    Slot::Uninit => unreachable!("the iterator binding is initialized"),
                };
                let leaves = self.interp.pattern_leaves(frame, pat, &value);
                self.interp.bind_irrefutable(frame, pat, value);
                self.conts.push(Cont::LoopBody(state));
                let span = self.interp.ast(self.module()).pat(pat).span;
                self.after_bindings(vec![(leaves, span)], Resume::Scoped(body))
            }
            LoopState::Range {
                pat,
                body,
                next,
                end,
                inclusive,
            } => {
                let Some(value) = advance_range(next, end, inclusive) else {
                    return Action::Value(Value::unit());
                };
                let (pat, body) = (*pat, *body);

                let frame = self.frames.last_mut().expect("active frame");
                self.interp.bind_irrefutable(frame, pat, Value::Int(value));
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
            LoopState::While { condition, .. } => {
                let condition = *condition;
                self.conts.push(Cont::WhileCond(state));
                Action::Eval(condition)
            }
            LoopState::Infinite { body } => {
                let body = *body;
                self.conts.push(Cont::LoopBody(state));
                self.scoped_expr(body)
            }
        }
    }

    pub(super) fn eval_place(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let span = self.interp.ast(module).expr(expr).span;
        let mut chain = Vec::new();
        let mut current = expr;
        let root = loop {
            match self.interp.ast(module).expr(current).kind.clone() {
                ast::ExprKind::Name(_) => {
                    break self.interp.tables(module).name_resolutions[&current];
                }
                ast::ExprKind::Field { base, .. } | ast::ExprKind::Index { base, .. } => {
                    chain.push(current);
                    current = base;
                }
                _ => unreachable!("place shape survived checking"),
            }
        };
        chain.reverse();
        let steps = chain
            .into_iter()
            .map(
                |step| match self.interp.ast(module).expr(step).kind.clone() {
                    ast::ExprKind::Field { .. } => {
                        PlaceStep::Field(self.interp.tables(module).field_resolutions[&step])
                    }
                    ast::ExprKind::Index { index, .. } => {
                        PlaceStep::Index(self.interp.tables(module).index_kind[&step], index)
                    }
                    _ => unreachable!("place shape survived checking"),
                },
            )
            .collect();
        self.next_place(PlaceState {
            root,
            steps,
            next: 0,
            projs: Vec::new(),
            span,
        })
    }

    pub(super) fn next_place(&mut self, mut state: PlaceState) -> Action {
        loop {
            if state.next == state.steps.len() {
                return Action::Place(Place {
                    root: state.root,
                    projs: state.projs,
                    span: state.span,
                });
            }
            let step = &state.steps[state.next];
            state.next += 1;
            match step {
                PlaceStep::Field(field) => state.projs.push(Proj::Field(*field)),
                PlaceStep::Index(kind, expr) => {
                    let (kind, expr) = (*kind, *expr);
                    self.conts.push(Cont::PlaceStep(state, kind));
                    return Action::Eval(expr);
                }
            }
        }
    }

    pub(super) fn read_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last().expect("active frame");
        self.interp.place_read(frame, place)
    }

    pub(super) fn write_place(
        &mut self,
        place: &Place,
        value: Value,
    ) -> Result<(), (Box<Signal>, Value)> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.place_write(frame, place, value)
    }

    pub(super) fn take_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.place_take(frame, place)
    }

    fn start_statement(&mut self, statement: ast::Stmt) -> Action {
        let module = self.module();
        match statement.kind {
            ast::StmtKind::RejectedFunction(_) => {
                unreachable!("rejected declaration survived checking")
            }
            ast::StmtKind::Let { target, value, .. } => {
                self.conts.push(Cont::Let {
                    pattern: target,
                    value,
                    span: statement.span,
                });
                Action::Eval(value)
            }
            ast::StmtKind::Assign { target, op, value } => {
                if let ast::ExprKind::Tuple(targets) =
                    self.interp.ast(module).expr(target).kind.clone()
                {
                    self.conts.push(Cont::TupleAssignValue {
                        targets,
                        source: value,
                        span: statement.span,
                    });
                    Action::Eval(value)
                } else {
                    self.conts.push(Cont::AssignPlace {
                        op,
                        value,
                        module,
                        span: statement.span,
                    });
                    Action::EvalPlace(target)
                }
            }
            ast::StmtKind::Expr(expr) => {
                self.conts.push(Cont::Discard(statement.span));
                Action::Eval(expr)
            }
            ast::StmtKind::Loop(loop_) => match loop_ {
                ast::LoopKind::Iter {
                    inout,
                    pat,
                    iterable,
                    body,
                } => {
                    if inout {
                        self.conts.push(Cont::InoutIterStart { pat, body });
                        return Action::EvalPlace(iterable);
                    }
                    let slot = self.interp.tables(module).iter_slots[&iterable];
                    let linear = self.ownership().linear_expr(iterable);
                    self.conts.push(Cont::IterStart {
                        pat,
                        body,
                        span: statement.span,
                        slot,
                        linear,
                    });
                    Action::Eval(iterable)
                }
                ast::LoopKind::While { condition, body } => {
                    self.next_loop(LoopState::While { condition, body })
                }
                ast::LoopKind::Infinite { body } => self.next_loop(LoopState::Infinite { body }),
            },
            ast::StmtKind::Assert { condition, message } => {
                let compared = match &self.interp.ast(module).expr(condition).kind {
                    ast::ExprKind::Binary { op, lhs, rhs }
                        if message.is_none() && op.is_comparison() =>
                    {
                        Some((*op, *lhs, *rhs))
                    }
                    _ => None,
                };
                if let Some((op, lhs, rhs)) = compared {
                    self.conts.push(Cont::AssertLhs {
                        op,
                        rhs,
                        module,
                        span: statement.span,
                    });
                    Action::Eval(lhs)
                } else {
                    self.conts.push(Cont::AssertCond {
                        message,
                        module,
                        span: statement.span,
                    });
                    Action::Eval(condition)
                }
            }
        }
    }
}

fn advance_range(next: &mut i64, end: &mut i64, inclusive: &mut bool) -> Option<i64> {
    let runs = if *inclusive {
        *next <= *end
    } else {
        *next < *end
    };
    if !runs {
        return None;
    }
    let value = *next;
    *next = match next.checked_add(1) {
        Some(value) => value,
        None => *end,
    };
    if value == i64::MAX {
        *inclusive = false;
        *end = i64::MAX;
    }
    Some(value)
}
