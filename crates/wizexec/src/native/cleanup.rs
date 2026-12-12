use std::collections::VecDeque;

use wizir::code::{BodyId, CleanupDrop, Op, Program, Reg};
use wizir::ids::{Close, ModuleId};
use wizir::span::Span;

use crate::execution::{CallOwnership, FailureSite, TaskKey};
use crate::interp::builtins::Host;
use crate::interp::value::{Value, argument_plan, owned_plan};
use crate::interp::{Panic, StackEntry};

use super::objects::{NativeCaller, NativeContinuationFrame};
use super::{CompiledProgram, NativeChunk, NativeHost, NativeObject, NativeSlot, NativeState};

type Leaves = VecDeque<(Close, Value)>;
type Site = (ModuleId, Span);

#[derive(Debug)]
pub enum NativeExecutionStep {
    Returned(Value),
    Failed(Box<Panic>),
    Suspended(NativeChunk, u32),
}

/// The compiled continuations of one task, including a closer that suspends its owning frame.
#[derive(Debug)]
pub struct NativeExecution {
    active: Option<Box<Activation>>,
    cleanup: Vec<Cleanup>,
}

#[derive(Debug)]
struct Activation {
    state: NativeState,
    stack: Vec<StackEntry>,
}

#[derive(Debug)]
struct Cleanup {
    leaves: Leaves,
    stack: Vec<StackEntry>,
    site: Site,
    failure: Option<Box<Panic>>,
    after: AfterCleanup,
}

#[derive(Debug)]
enum AfterCleanup {
    Instruction(Box<Activation>, Reg),
    Unwind(Unwind),
}

#[derive(Debug)]
struct Unwind {
    frames: Vec<NativeContinuationFrame>,
    base_stack: Vec<StackEntry>,
    failure_site: Site,
    caller: Option<NativeCaller>,
    return_plan: Option<u32>,
    cursor: Option<UnwindCursor>,
}

#[derive(Debug)]
struct UnwindCursor {
    entries: std::vec::IntoIter<CleanupDrop>,
    retiring: Option<Reg>,
}

impl NativeExecution {
    pub fn new(state: NativeState, stack: Vec<StackEntry>) -> Self {
        Self {
            active: Some(Box::new(Activation { state, stack })),
            cleanup: Vec::new(),
        }
    }

    pub fn state(&self) -> &NativeState {
        &self.active.as_ref().expect("an active native task").state
    }

    pub fn state_mut(&mut self) -> &mut NativeState {
        &mut self.active.as_mut().expect("an active native task").state
    }

    pub fn closing(&self) -> bool {
        !self.cleanup.is_empty()
    }

    pub fn fail(&mut self, host: &mut dyn NativeHost, mut failure: Box<Panic>) {
        let active = self.active.take().expect("an active native task");
        failure.stack = active.trace(host.program());
        self.cleanup.push(Cleanup::unwind(*active, host, failure));
    }

    pub fn step(
        &mut self,
        native: &CompiledProgram,
        host: &mut dyn NativeHost,
        task: TaskKey,
        mut fuel: u32,
    ) -> Result<NativeExecutionStep, String> {
        loop {
            if self.active.is_none() {
                if let Some(step) = self.advance_cleanup(native, host)? {
                    return Ok(step);
                }
                continue;
            }
            let (chunk, left) = native.run_chunk(self.state_mut(), host, task, fuel)?;
            fuel = left;
            match chunk {
                NativeChunk::Returned(reg) => {
                    let mut active = self.active.take().expect("a returning native task");
                    let value = active
                        .state
                        .take_value(reg)
                        .ok_or("native return has no value")?;
                    if self.cleanup.is_empty() {
                        return Ok(NativeExecutionStep::Returned(value));
                    }
                }
                NativeChunk::Cleanup { dst, plan } => {
                    let active = self.active.take().expect("an active native task");
                    self.cleanup
                        .push(Cleanup::instruction(active, host.program(), dst, plan));
                }
                NativeChunk::Raised(failure) => self.fail(host, failure),
                NativeChunk::Trapped(trap) => {
                    let site = site(host.program(), trap.body, trap.pc);
                    let failure = host.raise(site.0, site.1, trap.kind.message().to_string());
                    self.fail(host, failure);
                }
                NativeChunk::ResourceLimit(limit) => {
                    let info = host.program().body(self.state().body);
                    let (module, span) = match limit.site {
                        FailureSite::Source { module, span } => (module, span),
                        FailureSite::HostEntry => (info.module, info.span),
                    };
                    let mut failure = Panic::resource_limit(limit, module, span, Vec::new());
                    failure.unwind_module = info.module;
                    failure.unwind_span = info.span;
                    self.fail(host, Box::new(failure));
                }
                other => return Ok(NativeExecutionStep::Suspended(other, fuel)),
            }
        }
    }

    fn advance_cleanup(
        &mut self,
        native: &CompiledProgram,
        host: &mut dyn NativeHost,
    ) -> Result<Option<NativeExecutionStep>, String> {
        let cleanup = self.cleanup.last_mut().expect("a suspended cleanup");
        if let Some((close, value)) = cleanup.leaves.pop_front() {
            let (module, span) = cleanup.site;
            match close {
                Close::Builtin(id) => {
                    let kind = host.program().world.builtins[id.0 as usize].row.kind;
                    if let Err(failure) =
                        (host as &mut dyn Host).builtin(kind, vec![value], &[], module, span)
                    {
                        let mut failure = failure.panic;
                        failure.stack.clone_from(&cleanup.stack);
                        cleanup.record(failure);
                    }
                }
                Close::Fn(id) => {
                    let target = host.program().fns[id.0 as usize];
                    let body = host.program().body(target);
                    let mut state = native.start_region(target)?;
                    state.write_value(0, value);
                    state.box_parameters(&body.cells, 1);
                    let mut stack = cleanup.stack.clone();
                    stack.push(StackEntry {
                        name: body.name.as_str().into(),
                        module,
                        span,
                    });
                    self.active = Some(Box::new(Activation { state, stack }));
                }
            }
            return Ok(None);
        }
        if let AfterCleanup::Unwind(unwind) = &mut cleanup.after
            && let Some((leaves, site, stack)) = unwind.next(host)
        {
            cleanup.leaves = leaves;
            cleanup.site = site;
            cleanup.stack = stack;
            return Ok(None);
        }
        let cleanup = self.cleanup.pop().expect("a finished cleanup");
        match (cleanup.after, cleanup.failure) {
            (AfterCleanup::Instruction(mut active, dst), None) => {
                active.state.write_value(dst, Value::unit());
                active.state.pc += 1;
                self.active = Some(active);
            }
            (AfterCleanup::Instruction(mut active, _), Some(failure)) => {
                let (body, pc) = active.state.current();
                active.state.return_unwind = Some(host.program().suspended_plan(body, pc));
                self.cleanup.push(Cleanup::unwind(*active, host, failure));
            }
            (AfterCleanup::Unwind(_), Some(failure)) => match self.cleanup.last_mut() {
                Some(cleanup) => cleanup.record(failure),
                None => return Ok(Some(NativeExecutionStep::Failed(failure))),
            },
            (AfterCleanup::Unwind(_), None) => unreachable!("unwind starts with a failure"),
        }
        Ok(None)
    }
}

impl Cleanup {
    fn instruction(mut active: Box<Activation>, program: &Program, dst: Reg, plan: u32) -> Self {
        let stack = active.trace(program);
        let site = site(program, active.state.body, active.state.pc);
        let mut leaves = Leaves::new();
        for drop in &program.cleanups[plan as usize].entries {
            let value = match active.state.cell(drop.slot) {
                Some(cell) => std::mem::replace(&mut *cell.borrow_mut(), Value::unit()),
                None => active
                    .state
                    .take_value(drop.slot)
                    .unwrap_or_else(Value::unit),
            };
            leaves.extend(owned_plan(
                value,
                &program.world,
                &drop.moved,
                drop.holds_resource,
            ));
        }
        Self {
            leaves,
            stack,
            site,
            failure: None,
            after: AfterCleanup::Instruction(active, dst),
        }
    }

    fn unwind(active: Activation, host: &mut dyn NativeHost, failure: Box<Panic>) -> Self {
        let site = (failure.unwind_module, failure.unwind_span);
        let continuation = active.state.into_continuation();
        for frame in &continuation.frames {
            if let Some(caller) = frame.caller
                && let Op::ConstRef(_, id) =
                    host.program().body(caller.body).code[caller.call_pc as usize]
            {
                host.constants().remember_panic(id, &failure);
            }
        }
        Self {
            leaves: Leaves::new(),
            stack: Vec::new(),
            site,
            failure: Some(failure),
            after: AfterCleanup::Unwind(Unwind {
                frames: continuation.frames,
                base_stack: active.stack,
                failure_site: site,
                caller: None,
                return_plan: continuation.return_unwind,
                cursor: None,
            }),
        }
    }

    fn record(&mut self, failure: Box<Panic>) {
        match &mut self.failure {
            Some(primary) => primary.suppress(*failure),
            None => self.failure = Some(failure),
        }
    }
}

impl Activation {
    fn trace(&self, program: &Program) -> Vec<StackEntry> {
        let mut stack = self.stack.clone();
        let frames = &self.state.call_frames;
        for (index, caller) in frames.iter().enumerate() {
            let callee = frames
                .get(index + 1)
                .map_or(self.state.body, |frame| frame.body);
            push_call(&mut stack, program, callee, caller.body, caller.call_pc);
        }
        stack
    }
}

impl Unwind {
    fn next(&mut self, host: &mut dyn NativeHost) -> Option<(Leaves, Site, Vec<StackEntry>)> {
        loop {
            let program = host.program();
            let frame = self.frames.last_mut()?;
            let body = program.body(frame.body);
            let pc = self.caller.map_or(frame.pc, |caller| caller.call_pc);
            let cursor = self.cursor.get_or_insert_with(|| {
                let plan = self.return_plan.take().unwrap_or_else(|| {
                    if self.caller.is_some() {
                        program.suspended_plan(frame.body, pc)
                    } else {
                        body.unwind[pc as usize]
                    }
                });
                let plan = &program.cleanups[plan as usize];
                if matches!(frame.ownership, Some(CallOwnership::Refused)) {
                    let entries: Vec<_> = body
                        .params
                        .iter()
                        .enumerate()
                        .rev()
                        .filter(|(_, param)| param.owns_linear())
                        .map(|(reg, param)| {
                            CleanupDrop::intact(
                                reg as u32,
                                param.ownership == wizir::code::OwnershipClass::Resource,
                            )
                        })
                        .collect();
                    UnwindCursor {
                        entries: entries.into_iter(),
                        retiring: None,
                    }
                } else {
                    UnwindCursor {
                        entries: plan.entries.clone().into_iter(),
                        retiring: plan.retiring,
                    }
                }
            });
            let leaves = if let Some(drop) = cursor.entries.next() {
                owned_plan(
                    take_slot(&mut frame.slots[drop.slot as usize]),
                    &program.world,
                    &drop.moved,
                    drop.holds_resource,
                )
            } else if let Some(retiring) = cursor.retiring.take() {
                argument_plan(
                    take_slot(&mut frame.slots[retiring as usize]),
                    &program.world,
                )
            } else {
                let frame = self.frames.pop().expect("an unwinding frame");
                self.caller = frame.caller;
                self.cursor = None;
                if let Some(owner) = frame.ownership {
                    owner.retire(host.depth());
                }
                continue;
            };
            if !leaves.is_empty() {
                let site = self
                    .caller
                    .map_or(self.failure_site, |_| site(program, frame.body, pc));
                let mut stack = self.base_stack.clone();
                for frame in &self.frames {
                    if let Some(caller) = frame.caller {
                        push_call(&mut stack, program, frame.body, caller.body, caller.call_pc);
                    }
                }
                return Some((leaves, site, stack));
            }
        }
    }
}

fn take_slot(slot: &mut NativeSlot) -> Value {
    match std::mem::replace(slot, NativeSlot::Uninit) {
        NativeSlot::Owned(NativeObject::Cell(cell)) => {
            let value = std::mem::replace(&mut *cell.borrow_mut(), Value::unit());
            *slot = NativeSlot::Owned(NativeObject::Cell(cell));
            value
        }
        NativeSlot::Owned(object) => object.into_value(),
        NativeSlot::Scalar(value) => value.into_guest(),
        NativeSlot::Uninit => Value::unit(),
        NativeSlot::Borrowed { .. } | NativeSlot::Opaque => {
            unreachable!("a cleanup slot owns its value")
        }
    }
}

fn site(program: &Program, body: BodyId, pc: u32) -> Site {
    let body = program.body(body);
    (
        body.module,
        body.spans.get(pc as usize).copied().unwrap_or(body.span),
    )
}

fn push_call(
    stack: &mut Vec<StackEntry>,
    program: &Program,
    body: BodyId,
    caller: BodyId,
    pc: u32,
) {
    if matches!(
        program.body(caller).code[pc as usize],
        Op::ConstRef(..) | Op::CallDefault(..)
    ) {
        return;
    }
    let (module, span) = site(program, caller, pc);
    stack.push(StackEntry {
        name: program.body(body).name.as_str().into(),
        module,
        span,
    });
}
