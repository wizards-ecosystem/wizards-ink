use std::collections::VecDeque;

use crate::ast::Site;
use crate::check::types::ModuleId;
use crate::check::world::Close;
use crate::execution::CallAdmission;
use crate::interp::eval::Signal;
use crate::interp::value::{Value, argument_plan, cleanup_plan, cleanup_values, owned_plan};

use super::{Action, AfterCleanup, Cleanup, Cont, Machine, NamedCall, OwnedDrop};

impl Machine<'_, '_> {
    pub(super) fn start_abandon(&mut self, site: Site, signal: Signal) -> Action {
        self.start_cleanup(site, AfterCleanup::Signal(signal))
    }

    pub(super) fn start_cleanup(&mut self, site: Site, after: AfterCleanup) -> Action {
        let drops = self
            .frame_drops(site)
            .map(<[_]>::to_vec)
            .unwrap_or_default()
            .into_iter()
            .map(OwnedDrop::from)
            .collect();
        self.start_drops(drops, site, after)
    }

    pub(super) fn start_drops(
        &mut self,
        drops: Vec<OwnedDrop>,
        site: Site,
        after: AfterCleanup,
    ) -> Action {
        let module = self.module();
        self.next_cleanup(Cleanup {
            drops,
            ..Cleanup::new(module, site, after)
        })
    }

    pub(super) fn start_owned_values(
        &mut self,
        values: Vec<Value>,
        module: ModuleId,
        site: Site,
        after: AfterCleanup,
    ) -> Action {
        self.next_cleanup(Cleanup {
            leaves: cleanup_values(values, self.interp.run_world()),
            ..Cleanup::new(module, site, after)
        })
    }

    pub(super) fn start_failed_values(
        &mut self,
        values: Vec<Value>,
        pending: Option<Value>,
        module: ModuleId,
        site: Site,
        signal: Signal,
    ) -> Action {
        self.next_cleanup(Cleanup {
            leaves: cleanup_values(values, self.interp.run_world()),
            tail: pending.map_or_else(VecDeque::new, |value| {
                cleanup_plan(value, self.interp.run_world(), &[])
            }),
            ..Cleanup::new(module, site, AfterCleanup::Signal(signal))
        })
    }

    pub(super) fn start_unwind_cleanup(&mut self, signal: Signal) -> Action {
        let Signal::Panic(panic) = &signal else {
            unreachable!("only panics unwind frames")
        };
        let module = self.module();
        let site = panic
            .unwind_site
            .expect("an interpreted failure names the node it leaves its frame at");
        let entry = self
            .frames
            .last_mut()
            .expect("frame being unwound")
            .entry_drops
            .take();
        let drops = entry.unwrap_or_else(|| {
            self.frame_unwind_drops(site)
                .map(<[_]>::to_vec)
                .unwrap_or_default()
                .into_iter()
                .map(OwnedDrop::from)
                .collect()
        });
        self.next_cleanup(Cleanup {
            drops,
            ..Cleanup::new(module, site, AfterCleanup::Signal(signal))
        })
    }

    pub(super) fn next_cleanup(&mut self, mut state: Cleanup) -> Action {
        loop {
            if let Some((close, value)) = state.leaves.pop_front() {
                return self.close_value(state, close, value);
            }
            if state.next == state.drops.len() {
                if let Some((close, value)) = state.tail.pop_front() {
                    return self.close_value(state, close, value);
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
                (frame.take_slot(drop.slot), frame.closing && drop.slot == 0)
            };
            state.leaves = if argument {
                argument_plan(value, self.interp.run_world())
            } else {
                owned_plan(
                    value,
                    self.interp.run_world(),
                    &drop.moved,
                    drop.holds_resource,
                )
            };
        }
    }

    fn close_value(&mut self, state: Cleanup, close: Close, value: Value) -> Action {
        let caller_module = state.module;
        let site = state.site;
        self.conts.push(Cont::Cleanup(state));
        match close {
            Close::Fn(id) => self.enter_named(NamedCall {
                id,
                args: vec![value],
                writebacks: Vec::new(),
                expr: None,
                caller_module,
                site,
                admission: CallAdmission::Cleanup,
            }),
            Close::Builtin(id) => {
                self.enter_value(Value::Builtin(id), vec![value], caller_module, site)
            }
        }
    }
}
