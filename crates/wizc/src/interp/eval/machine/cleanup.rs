use std::collections::VecDeque;

use crate::check::types::ModuleId;
use crate::interp::CallAdmission;
use crate::interp::eval::{Signal, argument_plan};
use crate::interp::value::{Value, cleanup_plan, cleanup_values};
use crate::span::Span;

use super::{Abandon, Action, AfterCleanup, Cont, LoopState, Machine, OwnedDrop};

impl Machine<'_, '_> {
    pub(super) fn start_abandon(&mut self, span: Span, signal: Signal) -> Action {
        if matches!(&signal, Signal::Return(_))
            && let Err((failure, borrowed)) = self.commit_return_inouts()
        {
            let Signal::Return(returned) = signal else {
                unreachable!()
            };
            let Signal::Panic(panic) = &*failure else {
                unreachable!("a place write can only panic")
            };
            return self.start_failed_values(
                vec![borrowed],
                Some(returned),
                panic.unwind_module,
                panic.unwind_span,
                *failure,
            );
        }
        self.start_cleanup(span, AfterCleanup::Signal(signal))
    }

    pub(super) fn start_cleanup(&mut self, span: Span, after: AfterCleanup) -> Action {
        let drops = self
            .ownership()
            .drops(span)
            .map(<[_]>::to_vec)
            .unwrap_or_default()
            .into_iter()
            .map(OwnedDrop::from)
            .collect();
        self.start_drops(drops, span, after)
    }

    pub(super) fn start_drops(
        &mut self,
        drops: Vec<OwnedDrop>,
        span: Span,
        after: AfterCleanup,
    ) -> Action {
        let module = self.module();
        self.next_abandon(Abandon {
            drops,
            next: 0,
            leaves: VecDeque::new(),
            tail: VecDeque::new(),
            module,
            span,
            after,
            retire: None,
        })
    }

    pub(super) fn start_owned_values(
        &mut self,
        values: Vec<Value>,
        module: ModuleId,
        span: Span,
        after: AfterCleanup,
    ) -> Action {
        self.next_abandon(Abandon {
            drops: Vec::new(),
            next: 0,
            leaves: cleanup_values(values, self.interp.world()),
            tail: VecDeque::new(),
            module,
            span,
            after,
            retire: None,
        })
    }

    pub(super) fn start_failed_values(
        &mut self,
        values: Vec<Value>,
        pending: Option<Value>,
        module: ModuleId,
        span: Span,
        signal: Signal,
    ) -> Action {
        self.next_abandon(Abandon {
            drops: Vec::new(),
            next: 0,
            leaves: cleanup_values(values, self.interp.world()),
            tail: pending.map_or_else(VecDeque::new, |value| {
                cleanup_plan(value, self.interp.world(), &[])
            }),
            module,
            span,
            after: AfterCleanup::Signal(signal),
            retire: None,
        })
    }

    pub(super) fn start_failed_write(&mut self, failure: (Box<Signal>, Value)) -> Action {
        let (signal, value) = failure;
        let Signal::Panic(panic) = &*signal else {
            unreachable!("a place write can only panic")
        };
        self.start_failed_values(
            vec![value],
            None,
            panic.unwind_module,
            panic.unwind_span,
            *signal,
        )
    }

    pub(super) fn start_unwind_cleanup(&mut self, signal: Signal) -> Action {
        let Signal::Panic(panic) = &signal else {
            unreachable!("only panics unwind frames")
        };
        let module = self.module();
        let ownership = self.ownership();
        let drops = self
            .frames
            .last_mut()
            .expect("frame being unwound")
            .entry_drops
            .take()
            .unwrap_or_else(|| {
                ownership
                    .unwind_drops(panic.unwind_span)
                    .map(<[_]>::to_vec)
                    .unwrap_or_default()
                    .into_iter()
                    .map(OwnedDrop::from)
                    .collect()
            });
        self.next_abandon(Abandon {
            drops,
            next: 0,
            leaves: VecDeque::new(),
            tail: VecDeque::new(),
            module,
            span: panic.unwind_span,
            after: AfterCleanup::Signal(signal),
            retire: None,
        })
    }

    pub(super) fn next_abandon(&mut self, mut state: Abandon) -> Action {
        loop {
            if let Some((close, value)) = state.leaves.pop_front() {
                let module = state.module;
                let span = state.span;
                self.conts.push(Cont::Abandon(state));
                return self.enter_named(
                    close,
                    vec![value],
                    (Vec::new(), None),
                    module,
                    span,
                    CallAdmission::Cleanup,
                    false,
                );
            }
            if state.next == state.drops.len() {
                if let Some((close, value)) = state.tail.pop_front() {
                    let module = state.module;
                    let span = state.span;
                    self.conts.push(Cont::Abandon(state));
                    return self.enter_named(
                        close,
                        vec![value],
                        (Vec::new(), None),
                        module,
                        span,
                        CallAdmission::Cleanup,
                        false,
                    );
                }
                if let Some(ownership) = state.retire {
                    ownership.retire(&mut self.interp.depth);
                }
                return match state.after {
                    AfterCleanup::Signal(signal) => Action::Signal(signal),
                    AfterCleanup::Value(value) => Action::Value(value),
                };
            }
            let drop = &state.drops[state.next];
            state.next += 1;
            let (value, argument) = {
                let frame = self.frames.last_mut().expect("owner frame");
                (
                    self.interp.take_slot(frame, drop.slot),
                    frame.closing && drop.slot == 0,
                )
            };
            state.leaves = if argument {
                argument_plan(value, self.interp.world())
            } else {
                cleanup_plan(value, self.interp.world(), &drop.moved)
            };
        }
    }

    fn commit_return_inouts(&mut self) -> Result<(), (Box<Signal>, Value)> {
        let floor = self
            .conts
            .iter()
            .rposition(|cont| matches!(cont, Cont::Call(_)))
            .map_or(0, |index| index + 1);
        let commits: Vec<usize> = (floor..self.conts.len())
            .rev()
            .filter(|index| {
                matches!(
                    self.conts[*index],
                    Cont::LoopBody(LoopState::InoutItems { .. })
                )
            })
            .collect();
        for index in commits {
            let Cont::LoopBody(state) = self.conts.remove(index) else {
                unreachable!()
            };
            self.commit_inout(&state)?;
        }
        Ok(())
    }
}
