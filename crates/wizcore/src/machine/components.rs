use std::rc::Rc;

use super::{Control, Machine, Pending, Signal, Slot, Stepped};
use crate::foreign::{Action, ComponentCall, ComponentError, Raised};
use crate::prim::{Fail, Outcome};
use crate::rule::Rule;
use crate::term::{Mode, Prim, Site};
use crate::value::{Tag, Value, tags};

pub(super) struct Entry {
    pub(super) floor: usize,
    pub(super) held: Vec<Tag>,
}

impl Machine<'_> {
    pub(super) fn component(
        &mut self,
        prim: Prim,
        request: ComponentCall<'_>,
        temps: Vec<Value>,
        site: Site,
    ) -> Stepped {
        let arguments = match request.action {
            Action::Call { arguments, .. } => arguments,
            Action::Instantiate(_) | Action::Close(_) | Action::Release(_) => &[],
        };
        let mut held = Vec::new();
        for value in arguments.iter().chain(&temps) {
            tags(value, &mut held);
        }
        let host = self.driver.components();
        let result = host.run(request, &mut |callable, args| {
            self.enter_import(callable, args, site, &held)
        });
        if !matches!(
            result,
            Err(ComponentError::Rejected(_)
                | ComponentError::Invalid(_)
                | ComponentError::Stopped(_))
        ) {
            // A borrow crosses as an integer. Only a whole owned argument carries a tag.
            for value in arguments {
                if let Value::Datum(wrapper) = value
                    && let Some(tag) = wrapper.tag
                {
                    self.retire(tag)?;
                }
            }
        }
        let outcome = match result {
            Ok(value) => crate::prim::done(value),
            Err(ComponentError::Stopped(stop)) => {
                self.stopped = Some(*stop);
                return Ok(());
            }
            Err(ComponentError::Invalid(what)) => return Err(self.no_rule(Rule::PComponent, what)),
            Err(ComponentError::Raised(Raised(failure))) => {
                self.raised(&failure);
                self.unwind_values(temps, site, Pending::Signal(Signal::Fail(failure)));
                return Ok(());
            }
            Err(ComponentError::Rejected(message)) => Outcome::Failed {
                fail: Fail::Panic(message),
                rest: arguments.to_vec(),
            },
            Err(ComponentError::Panic(message)) => crate::prim::panic(message),
            Err(ComponentError::Trap(message)) => Outcome::Failed {
                fail: Fail::ComponentTrap(message),
                rest: Vec::new(),
            },
            Err(ComponentError::Fuel(limit)) => Outcome::Failed {
                fail: Fail::ComponentFuel(limit),
                rest: Vec::new(),
            },
        };
        self.finish_primitive(prim, Vec::new(), temps, site, outcome)
    }

    fn enter_import(
        &mut self,
        callable: &Value,
        args: Vec<Value>,
        site: Site,
        held: &[Tag],
    ) -> Result<Value, ComponentError> {
        let (code, closure) = match callable {
            Value::Fn(code) => (*code, None),
            Value::Closure(closure) => (closure.code, Some(Rc::clone(closure))),
            _ => {
                return Err(ComponentError::Invalid(
                    "a component import is not callable",
                ));
            }
        };
        let target = self
            .code(code)
            .map_err(|stuck| ComponentError::Stopped(Box::new(stuck.into())))?;
        if args.len() != target.params.len() {
            return Err(ComponentError::Invalid(
                "an import receives its declared arguments",
            ));
        }
        let params = target
            .params
            .iter()
            .zip(args)
            .map(|(param, arg)| match param.mode {
                Mode::Value => Ok(Slot::Val(arg)),
                Mode::Read => Ok(Slot::Loan(arg)),
                Mode::Inout => Err(ComponentError::Invalid(
                    "an import cannot take an inout argument",
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let floor = self.frames.len();
        self.dirty.push(Entry {
            floor: self.open_scopes(),
            held: held.to_vec(),
        });
        self.fire(Rule::RDirty);
        self.enter(
            &target,
            closure,
            params,
            Vec::new(),
            Vec::new(),
            site,
            false,
        );
        let result = self.run_import(floor);
        self.dirty.pop();
        result
    }

    fn run_import(&mut self, floor: usize) -> Result<Value, ComponentError> {
        while self.frames.len() > floor {
            self.advance()
                .map_err(|stop| ComponentError::Stopped(Box::new(stop)))?;
            if self.current.is_none() {
                return Err(ComponentError::Invalid(
                    "a component import left the running task",
                ));
            }
        }
        match std::mem::replace(&mut self.control, Control::Idle) {
            Control::Value(value) => Ok(value),
            Control::Signal(Signal::Fail(failure)) => Err(ComponentError::Raised(Raised(failure))),
            _ => Err(ComponentError::Invalid("a component import left no result")),
        }
    }
}
