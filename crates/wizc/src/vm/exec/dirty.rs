use std::rc::Rc;

use crate::execution::CallAdmission;
use crate::interp::StackEntry;
use crate::interp::value::Value;

use super::{Panic, Ret, Site, Trap, Vm};

impl Vm<'_> {
    /// [R-DIRTY]: runs a function or closure to completion on the current task with no scheduler turn, no cancellation delivery and no park.
    pub fn enter_dirty(&mut self, callable: Value, args: Vec<Value>) -> Trap<Value> {
        let floor = self.frames.len();
        let outer_unwind = self.unwind.take();
        self.dirty.push(floor);
        let result = self.run_dirty(callable, args, floor);
        self.dirty.pop();
        self.unwind = outer_unwind;
        result
    }

    /// Raises the carrier a dirty entry returned at the foreign call that made the entry.
    pub fn reraise(&mut self, mut carrier: Box<Panic>) {
        if let Some(site) = self.call_site() {
            carrier.unwind_module = site.module;
            carrier.unwind_span = site.span;
        }
        self.begin_unwind(carrier);
    }

    pub(super) fn call_site(&self) -> Option<Site> {
        let frame = self.frames.last()?;
        let caller = self.program.body(frame.body);
        let pc = frame.pc.saturating_sub(1);
        Some(Site {
            module: caller.module,
            span: caller.spans.get(pc).copied().unwrap_or(caller.span),
        })
    }

    pub(super) fn entering_dirty(&self) -> bool {
        !self.frames.is_empty() && self.dirty.last() == Some(&self.frames.len())
    }

    pub(super) fn dirty_floor(&self) -> usize {
        self.dirty.last().copied().unwrap_or(0)
    }

    fn run_dirty(&mut self, callable: Value, args: Vec<Value>, floor: usize) -> Trap<Value> {
        let (body, captures, name) = match callable {
            Value::Fn(value) => {
                let id = self.checked.world.fn_id(value.module, value.site);
                let name = self.checked.world.fn_info(id).name.clone();
                (self.program.fns[id.0 as usize], Vec::new(), name)
            }
            Value::Closure(closure) => (
                self.program.closure_target(&closure),
                closure.captures.clone(),
                "fn(..)".to_string(),
            ),
            other => unreachable!("a dirty entry runs a function or a closure, not {other:?}"),
        };
        let info = self.program.body(body);
        let fallback = Site {
            module: info.module,
            span: info.span,
        };
        let site = self.call_site().unwrap_or(fallback);
        Rc::make_mut(&mut self.stack).push(StackEntry {
            name,
            module: site.module,
            span: site.span,
        });
        let entry = self.push_frame(
            body,
            args,
            captures,
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: true,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        );
        if let Err(failure) = entry {
            self.begin_unwind(failure);
        }
        loop {
            match self.step()? {
                Some(value) if self.frames.len() == floor => return Ok(value),
                _ => {}
            }
        }
    }
}
