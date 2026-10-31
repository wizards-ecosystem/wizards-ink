use crate::check::ArgSource;
use crate::interp::eval::{Flow, Signal, Slot};
use crate::interp::value::{Value, cleanup_plan};

use super::{Action, AfterCleanup, Cont, LoopState, Machine, OwnedDrop};

impl Machine<'_, '_> {
    pub(super) fn unwind(&mut self, mut signal: Signal) -> Flow<Action> {
        loop {
            let Some(cont) = self.conts.pop() else {
                if matches!(signal, Signal::Panic(_)) {
                    self.conts.push(Cont::UnwindFrame(None));
                    return Ok(self.start_unwind_cleanup(signal));
                }
                return Err(Box::new(signal));
            };
            match cont {
                Cont::LoopBody(state) => match &signal {
                    Signal::Break => {
                        return Ok(match self.commit_inout(&state) {
                            Ok(()) => Action::Value(Value::unit()),
                            Err(failure) => self.start_failed_write(failure),
                        });
                    }
                    Signal::Continue => {
                        return Ok(match self.commit_inout(&state) {
                            Ok(()) => self.next_loop(state),
                            Err(failure) => self.start_failed_write(failure),
                        });
                    }
                    Signal::Panic(_) => {
                        if let LoopState::InoutItems { place, next, .. } = &state {
                            let frame = self.frames.last_mut().expect("active frame");
                            if let Err(failure) = self.interp.remove_vacancy(frame, place, next - 1)
                            {
                                let Signal::Panic(primary) = &mut signal else {
                                    unreachable!()
                                };
                                let Signal::Panic(failure) = *failure else {
                                    unreachable!()
                                };
                                primary.suppressed.push(failure);
                            }
                        }
                    }
                    Signal::Return(_) => {
                        if let Err(failure) = self.commit_inout(&state) {
                            return Ok(self.start_failed_write(failure));
                        }
                    }
                },
                Cont::Call(call) => {
                    if matches!(&signal, Signal::Return(_)) {
                        let Signal::Return(value) = signal else {
                            unreachable!()
                        };
                        return Ok(self.finish_call(call, value));
                    }
                    if matches!(signal, Signal::Panic(_)) {
                        self.conts.push(Cont::UnwindFrame(Some(call)));
                        return Ok(self.start_unwind_cleanup(signal));
                    }
                }
                Cont::UnwindFrame(boundary) => {
                    let Signal::Panic(panic) = &mut signal else {
                        unreachable!("only a panic unwinds a frame")
                    };
                    let Some(boundary) = boundary else {
                        return Err(Box::new(signal));
                    };
                    self.frames.pop().expect("panicking frame");
                    self.interp.stack.pop().expect("panicking stack entry");
                    panic.unwind_module = boundary.module;
                    panic.unwind_span = boundary.span;
                    boundary.ownership.retire(&mut self.interp.depth);
                }
                Cont::Abandon(mut state) => {
                    if let Signal::Panic(failure) = signal {
                        match &mut state.after {
                            AfterCleanup::Signal(Signal::Panic(primary)) => {
                                primary.suppressed.push(failure);
                            }
                            AfterCleanup::Value(_) => {
                                let ownership = self.ownership();
                                let frame = self.frames.last_mut().expect("cleanup owner frame");
                                let caller = frame.entry_drops.get_or_insert_with(|| {
                                    ownership
                                        .unwind_drops(state.span)
                                        .into_iter()
                                        .flatten()
                                        .cloned()
                                        .map(OwnedDrop::from)
                                        .collect()
                                });
                                caller.retain(|drop| {
                                    !state.drops.iter().any(|owned| owned.slot == drop.slot)
                                });
                                let after = std::mem::replace(
                                    &mut state.after,
                                    AfterCleanup::Signal(Signal::Panic(failure)),
                                );
                                let AfterCleanup::Value(value) = after else {
                                    unreachable!()
                                };
                                state.tail = cleanup_plan(value, self.interp.world(), &[]);
                            }
                            AfterCleanup::Signal(_) => {
                                state.after = AfterCleanup::Signal(Signal::Panic(failure));
                            }
                        }
                        return Ok(self.next_abandon(state));
                    }
                }
                // The jump's cleanup already closed every live owner, so what
                // an abandoned expression still lists is moved-from.
                Cont::FinishExpr { mark, .. }
                    if matches!(signal, Signal::Break | Signal::Continue) =>
                {
                    let frame = self.frames.last_mut().expect("active frame");
                    let abandoned = frame.temps.split_off(mark.min(frame.temps.len()));
                    for slot in abandoned {
                        if !matches!(frame.slots[slot as usize], Slot::Uninit) {
                            drop(self.interp.take_slot(frame, slot));
                        }
                    }
                }
                Cont::ReadDefaults(values, module, span) => {
                    return Ok(self.start_owned_values(
                        values,
                        module,
                        span,
                        AfterCleanup::Signal(signal),
                    ));
                }
                Cont::DefaultFrame(state) => {
                    self.conts.push(Cont::DefaultUnwind(state));
                    return Ok(self.start_unwind_cleanup(signal));
                }
                Cont::DefaultUnwind(mut state) => {
                    self.frames.pop().expect("default frame");
                    let module = self.module();
                    let Signal::Panic(panic) = &mut signal else {
                        unreachable!("a default expression can only fail with a panic")
                    };
                    panic.unwind_module = module;
                    panic.unwind_span = state.span;
                    let drops = self
                        .ownership()
                        .pre_call_drops(state.expr)
                        .into_iter()
                        .flatten()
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
                    return Ok(self.start_owned_values(
                        defaults,
                        module,
                        state.span,
                        AfterCleanup::Signal(signal),
                    ));
                }
                _ => {}
            }
        }
    }
}
