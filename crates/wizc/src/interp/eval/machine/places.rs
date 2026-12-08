use crate::ast;
use crate::interp::eval::{Flow, Place, Proj, Signal};
use wizexec::interp::value::Value;
use wizir::ids::{ExprId, Site};

use super::{Action, AfterCleanup, Cont, Machine, PlaceState, PlaceStep, TupleTarget};

impl Machine<'_, '_> {
    pub(super) fn resume_place(&mut self, cont: Cont, place: Place) -> Action {
        match cont {
            Cont::AssignPlace {
                op,
                value,
                module,
                site,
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
                    site,
                });
                Action::Eval(value)
            }
            Cont::TupleAssignPlace {
                targets,
                mut value,
                mut next,
                source,
                site,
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
                    self.start_cleanup(site, AfterCleanup::Value(Value::unit()))
                } else {
                    let target = targets[next].expr;
                    self.conts.push(Cont::TupleAssignPlace {
                        targets,
                        value,
                        next,
                        source,
                        site,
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
                let Some(target) = self.optional_target(value, state.optional) else {
                    return Action::Value(self.interp.none_value());
                };
                state.receiver_value = Some(target);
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
            _ => unreachable!("value continuation received a place"),
        }
    }

    pub(super) fn eval_place(&mut self, expr: ExprId) -> Action {
        let module = self.module();
        let site = Site::Expr(expr);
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
            site,
        })
    }

    pub(super) fn next_place(&mut self, mut state: PlaceState) -> Action {
        loop {
            if state.next == state.steps.len() {
                return Action::Place(Place {
                    root: state.root,
                    projs: state.projs,
                    site: state.site,
                });
            }
            let step = &state.steps[state.next];
            state.next += 1;
            match step {
                PlaceStep::Field(field) => state.projs.push(Proj::Field(*field)),
                PlaceStep::Index(kind, expr) => {
                    let (kind, expr) = (*kind, *expr);
                    if kind.is_domain() {
                        let module = self.module();
                        let refusal = wizexec::interp::DOMAIN_VM_ONLY;
                        return Action::Signal(*self.interp.panic_at(module, state.site, refusal));
                    }
                    self.conts.push(Cont::PlaceStep(state, kind));
                    return Action::Eval(expr);
                }
            }
        }
    }

    pub(super) fn read_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last().expect("active frame");
        self.interp.read_place(frame, place)
    }

    pub(super) fn write_place(
        &mut self,
        place: &Place,
        value: Value,
    ) -> Result<(), (Box<Signal>, Value)> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.write_place(frame, place, value)
    }

    pub(super) fn take_place(&mut self, place: &Place) -> Flow<Value> {
        let frame = self.frames.last_mut().expect("active frame");
        self.interp.take_place(frame, place)
    }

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
            if !self.frame_tables().linear_expr(*target) {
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
            .frame_tables()
            .linear_temp(source)
            .expect("a moved tuple source has a temporary");
        let frame = self.frames.last_mut().expect("active frame");
        let mut tuple = frame.take_slot(slot);
        let previous = Self::swap_tuple_path(&mut tuple, path, value);
        frame.write_slot(slot, tuple);
        previous
    }

    fn static_place(&self, expr: ExprId) -> Option<Place> {
        let module = self.module();
        let site = Site::Expr(expr);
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
            site,
        })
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
}
