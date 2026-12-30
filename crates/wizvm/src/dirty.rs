use wizexec::execution::CallAdmission;
use wizexec::foreign::foreign_outcome;
use wizexec::interp::Panic;
use wizexec::interp::builtins::{
    BuiltinFailure, BuiltinSuccess, Outcome, OwnedValue, RetainMask, wait_kind,
};
use wizexec::interp::value::{Block, FnValue, Value, cleanup_values};
use wizexec::runtime::RuntimeDriver;
use wizexec::runtime::observations::{Boundary, Kind, Observation, SourceSite, Task};
use wizir::ids::Close;

use super::scheduler::CALLBACK_PARKED;
use super::{Ret, Site, Trap, Vm};

impl Vm<'_> {
    /// [R-DIRTY]: runs the callable to completion on the current task: no scheduler turn, no cancellation, no park.
    pub fn enter_dirty(&mut self, callable: Value, args: Vec<Value>) -> Trap<Value> {
        let floor = self.frames.len();
        let outer_unwind = self.unwind.take();
        self.dirty.push(floor);
        self.observe_foreign(Kind::ForeignBegin {
            boundary: Boundary::Dirty,
        });
        let result = self.run_dirty(callable, args, floor);
        self.observe_foreign(Kind::ForeignEnd {
            boundary: Boundary::Dirty,
            outcome: foreign_outcome(&result),
        });
        self.dirty.pop();
        self.unwind = outer_unwind;
        result
    }

    pub(super) fn observe_foreign(&mut self, kind: Kind) {
        let key = self.current_key();
        let site = self.call_site().map(|site| SourceSite {
            module: site.module.0,
            span: site.span,
            body: None,
            pc: None,
        });
        self.driver.observe(Observation {
            task: Some(Task {
                slot: key.slot,
                generation: key.generation,
            }),
            site,
            kind,
        });
    }

    pub(super) fn call_site(&self) -> Option<Site> {
        let frame = self.frames.last()?;
        let caller = self.program.body(frame.body);
        let pc = frame.pc.saturating_sub(1);
        Some(Site {
            module: caller.module,
            span: caller.span_at(pc),
        })
    }

    pub(super) fn entering_dirty(&self) -> bool {
        !self.frames.is_empty() && self.dirty.last() == Some(&self.frames.len())
    }

    pub(super) fn callback_parked(&self, site: Site) -> Box<Panic> {
        self.raise_boxed(site.module, site.span, CALLBACK_PARKED.to_string())
    }

    pub(super) fn dirty_floor(&self) -> usize {
        self.dirty.last().copied().unwrap_or(0)
    }

    fn run_dirty(&mut self, callable: Value, args: Vec<Value>, floor: usize) -> Trap<Value> {
        self.run_foreign_value(callable, args, floor, CallAdmission::Guest)
    }

    fn run_foreign_value(
        &mut self,
        callable: Value,
        args: Vec<Value>,
        floor: usize,
        admission: CallAdmission,
    ) -> Trap<Value> {
        let site = self.call_site().unwrap_or(Site {
            module: wizir::ids::ModuleId(0),
            span: wizir::span::Span::new(0, 0),
        });
        let entry = self.enter_value(
            callable,
            args,
            &RetainMask::default(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: true,
                cache_const: None,
            },
            site,
            admission,
        );
        match entry {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => {}
            Err(failure) if self.frames.len() == floor => return Err(failure),
            Err(failure) => self.begin_unwind(failure),
        }
        loop {
            match self.step()? {
                Some(value) if self.frames.len() == floor => return Ok(value),
                _ => {}
            }
        }
    }

    pub(super) fn foreign_builtin(
        &mut self,
        kind: wizir::builtin::Builtin,
        mut args: Vec<Value>,
        retain: &RetainMask,
        site: Site,
    ) -> Trap<Value> {
        let pc = self.frames.last().map(|frame| frame.pc);
        let outcome = if let Some(wait) = wait_kind(kind) {
            match self.host_wait(wait, &mut args, retain.as_slice(), site) {
                Ok(Some(outcome)) => outcome,
                Ok(None) => unreachable!("a foreign entry cannot park"),
                Err(panic) => Err(BuiltinFailure {
                    panic,
                    owned: args
                        .into_iter()
                        .enumerate()
                        .map(|(param, value)| OwnedValue { param, value })
                        .collect(),
                }),
            }
        } else if let Some(outcome) = self.concurrency(kind, &args, site) {
            match outcome {
                Ok(Some(value)) => Ok(BuiltinSuccess {
                    value,
                    writeback: None,
                    owned: Vec::new(),
                }),
                Ok(None) => unreachable!("a foreign entry cannot park"),
                Err(panic) => Err(BuiltinFailure {
                    panic,
                    owned: args
                        .into_iter()
                        .enumerate()
                        .map(|(param, value)| OwnedValue { param, value })
                        .collect(),
                }),
            }
        } else {
            self.run_builtin(kind, args, retain.as_slice(), site)
        };
        if let Some(pc) = pc {
            self.frames
                .last_mut()
                .expect("the foreign caller stays live")
                .pc = pc;
        }
        self.finish_foreign_outcome(outcome, site)
    }

    pub(super) fn foreign_construct(
        &mut self,
        args: Vec<Value>,
        shape: (u8, u32, u32),
        wrap: fn(Block) -> Value,
        site: Site,
    ) -> Trap<Value> {
        let outcome = match Block::try_new(
            &self.memory,
            self.current_key(),
            shape.0,
            shape.1,
            shape.2,
            args.iter().cloned(),
        ) {
            Ok(block) => Ok(BuiltinSuccess {
                value: wrap(block),
                writeback: None,
                owned: Vec::new(),
            }),
            Err(refusal) => Err(BuiltinFailure {
                panic: self.allocation_failure(refusal, site),
                owned: args
                    .into_iter()
                    .enumerate()
                    .map(|(param, value)| OwnedValue { param, value })
                    .collect(),
            }),
        };
        self.finish_foreign_outcome(outcome, site)
    }

    fn finish_foreign_outcome(&mut self, outcome: Outcome, site: Site) -> Trap<Value> {
        let (mut value, mut owned, mut primary) = match outcome {
            Ok(mut success) => {
                let mut primary = success
                    .value
                    .admit_host(&self.memory, self.current_key())
                    .err()
                    .map(|refusal| self.allocation_failure(refusal, site));
                if let Some(writeback) = success.writeback {
                    success.owned.push(OwnedValue {
                        param: 0,
                        value: writeback,
                    });
                    primary.get_or_insert_with(|| {
                        self.raise_boxed(
                            site.module,
                            site.span,
                            "a foreign callable cannot write back an argument".into(),
                        )
                    });
                }
                (Some(success.value), success.owned, primary)
            }
            Err(failure) => (None, failure.owned, Some(failure.panic)),
        };
        owned.sort_by_key(|owned| owned.param);
        let mut leaves = cleanup_values(
            owned.into_iter().map(|owned| owned.value).collect(),
            &self.program.world,
        );
        if primary.is_some() {
            leaves.extend(cleanup_values(
                value.take().into_iter().collect(),
                &self.program.world,
            ));
        }
        while let Some((close, held)) = leaves.pop_front() {
            let result = match close {
                Close::Builtin(id) => self.run_release(id, held, site),
                Close::Fn(id) => {
                    let info = self.program.world.fn_info(id);
                    let callable = Value::Fn(FnValue {
                        module: info.module,
                        site: info.site,
                        instance: info.instance,
                    });
                    self.run_foreign_value(
                        callable,
                        vec![held],
                        self.frames.len(),
                        CallAdmission::Cleanup,
                    )
                    .map(|_| ())
                }
            };
            if let Err(failure) = result {
                if let Some(primary) = &mut primary {
                    super::unwind::attach_failure(primary, *failure);
                } else {
                    primary = Some(failure);
                    leaves.extend(cleanup_values(
                        value.take().into_iter().collect(),
                        &self.program.world,
                    ));
                }
            }
        }
        match primary {
            Some(failure) => Err(failure),
            None => Ok(value.expect("a successful foreign call returns its value")),
        }
    }
}
