use std::collections::VecDeque;

use wizir::code::{BodyId, CleanupDrop, Op, OwnershipClass, Place, Program, Proj, Reg, Root};
use wizir::ids::{Close, ModuleId};
use wizir::span::Span;

use crate::execution::{CallOwnership, FailureSite, TaskKey};
use crate::interp::builtins::Host;
use crate::interp::value::{
    Capture, Heap, MapKey, PlaceError, PlaceStep, SliceRequest, Value, WzMap, argument_plan,
    cleanup_plan, cleanup_values, owned_plan, retired_leaves,
};
use crate::interp::{Panic, StackEntry};

use super::objects::{NativeCaller, NativeContinuationFrame};
use super::{CompiledProgram, NativeChunk, NativeHost, NativeObject, NativeSlot, NativeState};

type Leaves = VecDeque<(Close, Value)>;
type Site = (ModuleId, Span);

#[derive(Debug)]
pub(super) struct NativeDelivery {
    pub(super) leaves: Leaves,
    pub(super) value: Option<Value>,
    pub(super) failure: Option<Box<Panic>>,
    pub(super) ownership: Option<CallOwnership>,
    pub(super) site: Option<Site>,
}

#[derive(Debug)]
pub enum NativeExecutionStep {
    Returned(Value),
    Failed(Box<Panic>),
    Terminating(Box<Panic>, u32),
    Checkpoint(u32),
    Suspended(NativeChunk, u32),
    RetireScope {
        scope: usize,
        site: (ModuleId, Span),
    },
}

/// The compiled continuations of one task, including a closer that suspends its owning frame.
#[derive(Debug)]
pub struct NativeExecution {
    active: Option<Box<Activation>>,
    cleanup: Vec<Cleanup>,
    termination_reported: bool,
}

#[derive(Debug)]
struct Activation {
    state: NativeState,
    stack: Vec<StackEntry>,
    scopes: Vec<ScopeBoundary>,
    entered: bool,
}

#[derive(Debug)]
struct ScopeBoundary {
    key: usize,
    frame_depth: usize,
    entry_owners: Vec<Reg>,
}

#[derive(Debug)]
struct Cleanup {
    leaves: Leaves,
    stack: Vec<StackEntry>,
    site: Site,
    failure: Option<Box<Panic>>,
    ownership: Option<CallOwnership>,
    after: AfterCleanup,
}

#[derive(Debug)]
enum AfterCleanup {
    Instruction {
        active: Box<Activation>,
        dst: Option<Reg>,
        delivery: Option<Value>,
        advance: bool,
    },
    Return(Option<Value>),
    Unwind(Unwind),
}

#[derive(Debug)]
struct Unwind {
    frames: Vec<NativeContinuationFrame>,
    base_stack: Vec<StackEntry>,
    scopes: Vec<ScopeBoundary>,
    entry_frame: Option<usize>,
    failure_site: Site,
    caller: Option<NativeCaller>,
    return_plan: Option<u32>,
    cursor: Option<UnwindCursor>,
}

#[derive(Debug)]
struct UnwindCursor {
    entries: std::vec::IntoIter<CleanupDrop>,
    retiring: Option<Reg>,
    vacancies: Vec<Place>,
}

enum UnwindWork {
    Leaves(Leaves),
    Scope(usize),
}

impl NativeExecution {
    pub fn new(mut state: NativeState, stack: Vec<StackEntry>) -> Self {
        state.reuse_frames = true;
        Self {
            active: Some(Box::new(Activation {
                state,
                stack,
                scopes: Vec::new(),
                entered: false,
            })),
            cleanup: Vec::new(),
            termination_reported: false,
        }
    }

    pub fn state(&self) -> &NativeState {
        &self.active.as_ref().expect("an active native task").state
    }

    pub(super) fn begin_delivery(&mut self, program: &Program, dst: Reg) -> Result<(), String> {
        let mut active = self.active.take().expect("an active native task");
        let delivery = active
            .state
            .delivery
            .take()
            .ok_or("a suspended builtin has no delivery")?;
        self.cleanup
            .push(Cleanup::delivery(active, program, Some(dst), delivery));
        Ok(())
    }

    pub fn state_mut(&mut self) -> &mut NativeState {
        &mut self.active.as_mut().expect("an active native task").state
    }

    pub fn closing(&self) -> bool {
        !self.cleanup.is_empty()
    }

    pub(super) fn trace(&self, program: &Program) -> Vec<StackEntry> {
        self.active
            .as_ref()
            .expect("an active native task")
            .trace(program)
    }

    pub(super) fn has_active_scope(&self, scope: usize) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.scopes.iter().any(|boundary| boundary.key == scope))
    }

    pub(super) fn current_site(&self, program: &Program) -> Option<(Site, Vec<StackEntry>)> {
        if let Some(active) = &self.active {
            let (body, pc) = active.state.current();
            return Some((site(program, body, pc), active.trace(program)));
        }
        let cleanup = self.cleanup.last()?;
        let stack = if let AfterCleanup::Unwind(unwind) = &cleanup.after {
            unwind.trace(program)
        } else {
            cleanup.stack.clone()
        };
        Some((cleanup.site, stack))
    }

    pub(super) fn suppress_deadlock(&mut self, site: Site, message: &str) {
        let cleanup = self
            .cleanup
            .last_mut()
            .expect("a scope waits during unwind");
        cleanup.record(Box::new(Panic::new(
            message.into(),
            crate::execution::FailureCause::Deadlock,
            site.0,
            site.1,
            cleanup.stack.clone(),
        )));
    }

    pub(super) fn retire_finished(
        &mut self,
        outcome: Result<Value, Box<Panic>>,
        values: Vec<Value>,
        site: Site,
        host: &dyn NativeHost,
    ) -> Option<Result<Value, Box<Panic>>> {
        let leaves = scope_leaves(values, host.program());
        if leaves.is_empty() {
            return Some(outcome);
        }
        let (value, failure) = match outcome {
            Ok(value) => (Some(value), None),
            Err(failure) => (None, Some(failure)),
        };
        self.cleanup.push(Cleanup {
            leaves,
            stack: failure
                .as_ref()
                .map_or_else(Vec::new, |failure| failure.stack.clone()),
            site,
            failure,
            ownership: None,
            after: AfterCleanup::Return(value),
        });
        None
    }

    pub(super) fn retire_pending(&mut self, host: &dyn NativeHost) {
        let leaves = retired_leaves(&host.program().world);
        if leaves.is_empty() {
            return;
        }
        let active = self
            .active
            .take()
            .expect("an active native task retires values");
        let program = host.program();
        self.cleanup.push(Cleanup {
            stack: active.trace(program),
            site: site(program, active.state.body, active.state.pc),
            leaves,
            failure: None,
            ownership: None,
            after: AfterCleanup::Instruction {
                active,
                dst: None,
                delivery: None,
                advance: false,
            },
        });
    }

    pub fn open_scope(&mut self, scope: usize, program: &Program) {
        let active = self.active.as_mut().expect("an active native task");
        let (body, pc) = active.state.current();
        let plan = program.body(body).unwind[pc as usize];
        active.scopes.push(ScopeBoundary {
            key: scope,
            frame_depth: active.state.call_frames.len() + 1,
            entry_owners: program.cleanups[plan as usize]
                .entries
                .iter()
                .map(|drop| drop.slot)
                .collect(),
        });
    }

    pub fn forget_scope(&mut self, scope: usize) {
        let active = self.active.as_mut().expect("an active native task");
        let boundary = active.scopes.pop().expect("an open native scope");
        assert_eq!(boundary.key, scope);
        assert_eq!(boundary.frame_depth, active.state.call_frames.len() + 1);
    }

    pub fn exit_scope(&mut self, scope: usize, values: Vec<Value>, host: &mut dyn NativeHost) {
        self.forget_scope(scope);
        if values.is_empty() {
            self.state_mut().pc += 1;
            return;
        }
        let active = self.active.take().expect("an active native task");
        let delivery = NativeDelivery {
            leaves: scope_leaves(values, host.program()),
            value: None,
            failure: None,
            ownership: None,
            site: None,
        };
        self.cleanup
            .push(Cleanup::delivery(active, host.program(), None, delivery));
    }

    pub fn settle_scope(
        &mut self,
        scope: usize,
        values: Vec<Value>,
        failure: Option<Box<Panic>>,
        host: &mut dyn NativeHost,
    ) {
        assert!(
            self.active.is_none(),
            "a scope unwinds while no compiled frame runs"
        );
        let cleanup = self.cleanup.last_mut().expect("an active unwind");
        let AfterCleanup::Unwind(unwind) = &mut cleanup.after else {
            unreachable!("the task was asked to settle an unwinding scope");
        };
        assert_eq!(unwind.scopes.pop().expect("an unwinding scope").key, scope);
        assert!(
            cleanup.leaves.is_empty(),
            "older cleanup waits for this scope"
        );
        cleanup.leaves = scope_leaves(values, host.program());
        if let Some(failure) = failure {
            cleanup.record(failure);
        }
    }

    pub fn fail(&mut self, host: &mut dyn NativeHost, mut failure: Box<Panic>) {
        failure.stack = self.trace(host.program());
        self.fail_preserving_stack(host, failure);
    }

    pub(super) fn fail_preserving_stack(&mut self, host: &mut dyn NativeHost, failure: Box<Panic>) {
        self.fail_delivery(host, failure, None);
    }

    pub(super) fn fail_delivery(
        &mut self,
        host: &mut dyn NativeHost,
        failure: Box<Panic>,
        received: Option<Value>,
    ) {
        let mut leaves = received.map_or_else(Leaves::new, |value| {
            cleanup_plan(value, &host.program().world, &[])
        });
        leaves.extend(retired_leaves(&host.program().world));
        let active = self.active.take().expect("an active native task");
        let mut cleanup = Cleanup::unwind(*active, host, failure);
        if !leaves.is_empty() {
            cleanup
                .stack
                .clone_from(&cleanup.failure.as_ref().expect("a failed delivery").stack);
            leaves.append(&mut cleanup.leaves);
            cleanup.leaves = leaves;
        }
        self.cleanup.push(cleanup);
    }

    pub fn step(
        &mut self,
        native: &CompiledProgram,
        host: &mut dyn NativeHost,
        task: TaskKey,
        mut fuel: u32,
    ) -> Result<NativeExecutionStep, String> {
        loop {
            if !self.termination_reported
                && let Some(failure) = self.cleanup.iter().rev().find_map(|cleanup| {
                    cleanup
                        .failure
                        .as_ref()
                        .filter(|failure| failure.cause.termination().is_some())
                })
            {
                self.termination_reported = true;
                return Ok(NativeExecutionStep::Terminating(failure.clone(), fuel));
            }
            let Some(active) = &mut self.active else {
                if let Some(step) = self.advance_cleanup(native, host)? {
                    return Ok(step);
                }
                if self.active.is_some() && self.cleanup.is_empty() {
                    return Ok(NativeExecutionStep::Checkpoint(fuel));
                }
                continue;
            };
            active.entered |= fuel != 0;
            let (chunk, left) = native.run_chunk(&mut active.state, host, task, fuel)?;
            fuel = left;
            match chunk {
                NativeChunk::Returned(reg) => {
                    let mut active = self.active.take().expect("a returning native task");
                    let value = active
                        .state
                        .take_value(reg)
                        .ok_or("native return has no value")?;
                    let program = host.program();
                    let site = site(program, active.state.body, active.state.pc);
                    let stack = active.trace(program);
                    drop(active);
                    if !self.cleanup.is_empty() {
                        continue;
                    }
                    let leaves = retired_leaves(&program.world);
                    if !leaves.is_empty() {
                        self.cleanup.push(Cleanup {
                            leaves,
                            stack,
                            site,
                            failure: None,
                            ownership: None,
                            after: AfterCleanup::Return(Some(value)),
                        });
                        continue;
                    }
                    return Ok(NativeExecutionStep::Returned(value));
                }
                NativeChunk::Retire => self.retire_pending(host),
                NativeChunk::Cleanup { dst, plan } => {
                    let active = self.active.take().expect("an active native task");
                    self.cleanup
                        .push(Cleanup::instruction(active, host.program(), dst, plan));
                }
                NativeChunk::MapLiteral { dst, start, pairs } => {
                    let active = self.active.take().expect("an active native task");
                    self.cleanup.push(Cleanup::map_literal(
                        active,
                        host.program(),
                        dst,
                        start,
                        pairs,
                    ));
                }
                NativeChunk::CallDelivery { dst } => self.begin_delivery(host.program(), dst)?,
                NativeChunk::Raised(mut failure) => {
                    // A synchronous import has already unwound its own frames.
                    // Prepend the compiled caller exactly once at each boundary.
                    let mut stack = self.trace(host.program());
                    stack.append(&mut failure.stack);
                    failure.stack = stack;
                    self.fail_preserving_stack(host, failure);
                }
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
                        (host as &mut dyn Host).builtin(kind, &mut vec![value], &[], module, span)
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
                    state.reuse_frames = true;
                    state.write_value(0, value);
                    state.box_parameters(&body.cells, 1);
                    let mut stack = cleanup.stack.clone();
                    stack.push(StackEntry {
                        name: body.name.as_str().into(),
                        module,
                        span,
                    });
                    self.active = Some(Box::new(Activation {
                        state,
                        stack,
                        scopes: Vec::new(),
                        entered: false,
                    }));
                }
            }
            return Ok(None);
        }
        cleanup.leaves = retired_leaves(&host.program().world);
        if !cleanup.leaves.is_empty() {
            return Ok(None);
        }
        if let AfterCleanup::Unwind(unwind) = &mut cleanup.after
            && let Some((work, site, stack)) =
                unwind.next(host, cleanup.failure.as_mut().expect("an unwind's failure"))
        {
            cleanup.site = site;
            cleanup.stack = stack;
            match work {
                UnwindWork::Leaves(leaves) => cleanup.leaves = leaves,
                UnwindWork::Scope(scope) => {
                    return Ok(Some(NativeExecutionStep::RetireScope { scope, site }));
                }
            }
            return Ok(None);
        }
        if cleanup.failure.is_some()
            && let Some(value) = match &mut cleanup.after {
                AfterCleanup::Instruction { delivery, .. } | AfterCleanup::Return(delivery) => {
                    delivery.take()
                }
                AfterCleanup::Unwind(_) => None,
            }
        {
            cleanup.leaves = cleanup_plan(value, &host.program().world, &[]);
            return Ok(None);
        }
        let cleanup = self.cleanup.pop().expect("a finished cleanup");
        if let Some(ownership) = cleanup.ownership {
            ownership.retire(host.depth());
        }
        match (cleanup.after, cleanup.failure) {
            (AfterCleanup::Return(value), None) => {
                if self.cleanup.is_empty() {
                    return Ok(Some(NativeExecutionStep::Returned(
                        value.expect("a successful return retains its result"),
                    )));
                }
            }
            (
                AfterCleanup::Instruction {
                    mut active,
                    dst,
                    delivery,
                    advance,
                },
                None,
            ) => {
                if let Some(dst) = dst {
                    active
                        .state
                        .write_value(dst, delivery.unwrap_or_else(Value::unit));
                }
                if advance {
                    active.state.return_unwind = None;
                }
                active.state.pc += u32::from(advance);
                self.active = Some(active);
            }
            (
                AfterCleanup::Instruction {
                    mut active,
                    advance,
                    ..
                },
                Some(failure),
            ) => {
                if advance {
                    let (body, pc) = active.state.current();
                    active
                        .state
                        .return_unwind
                        .get_or_insert_with(|| host.program().suspended_plan(body, pc));
                }
                self.cleanup.push(Cleanup::unwind(*active, host, failure));
            }
            (AfterCleanup::Unwind(_) | AfterCleanup::Return(_), Some(failure)) => {
                match self.cleanup.last_mut() {
                    Some(cleanup) => cleanup.record(failure),
                    None => return Ok(Some(NativeExecutionStep::Failed(failure))),
                }
            }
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
            leaves.extend(retired_leaves(&program.world));
        }
        Self {
            leaves,
            stack,
            site,
            failure: None,
            ownership: None,
            after: AfterCleanup::Instruction {
                active,
                dst: Some(dst),
                delivery: None,
                advance: true,
            },
        }
    }

    fn map_literal(
        mut active: Box<Activation>,
        program: &Program,
        dst: Reg,
        start: Reg,
        pairs: u32,
    ) -> Self {
        let entries = (0..pairs).map(|pair| {
            let reg = start + pair * 2;
            let key = active.state.take_value(reg).expect("a map key operand");
            let value = active
                .state
                .take_value(reg + 1)
                .expect("a map value operand");
            (key, value)
        });
        let (map, displaced) = WzMap::from_pairs(entries, true);
        let delivery = NativeDelivery {
            leaves: cleanup_values(displaced, &program.world),
            value: Some(Value::Map(Heap::new(map))),
            failure: None,
            ownership: None,
            site: None,
        };
        Self::delivery(active, program, Some(dst), delivery)
    }

    fn delivery(
        active: Box<Activation>,
        program: &Program,
        dst: Option<Reg>,
        mut delivery: NativeDelivery,
    ) -> Self {
        let stack = active.trace(program);
        if let Some(failure) = &mut delivery.failure {
            failure.stack.clone_from(&stack);
        }
        Self {
            leaves: delivery.leaves,
            stack,
            site: delivery
                .site
                .unwrap_or_else(|| site(program, active.state.body, active.state.pc)),
            failure: delivery.failure,
            ownership: delivery.ownership,
            after: AfterCleanup::Instruction {
                active,
                dst,
                delivery: delivery.value,
                advance: true,
            },
        }
    }

    fn unwind(active: Activation, host: &mut dyn NativeHost, failure: Box<Panic>) -> Self {
        let site = (failure.unwind_module, failure.unwind_span);
        let mut continuation = active.state.into_continuation();
        for frame in &continuation.frames {
            if let Some(caller) = frame.caller
                && let Op::ConstRef(_, id) =
                    host.program().body(caller.body).code[caller.call_pc as usize]
            {
                host.constants().remember_panic(id, &failure);
            }
        }
        let depth = continuation.frames.len();
        let frame = continuation
            .frames
            .last_mut()
            .expect("an unwinding activation has a frame");
        let unstarted = !active.entered || matches!(frame.ownership, Some(CallOwnership::Refused));
        let leaves = if unstarted {
            abandoned_captures(frame, host.program())
        } else {
            Leaves::new()
        };
        let stack = if leaves.is_empty() {
            Vec::new()
        } else {
            failure.stack.clone()
        };
        Self {
            leaves,
            stack,
            site,
            failure: Some(failure),
            ownership: None,
            after: AfterCleanup::Unwind(Unwind {
                frames: continuation.frames,
                base_stack: active.stack,
                scopes: active.scopes,
                entry_frame: unstarted.then_some(depth),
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
    fn next(
        &mut self,
        host: &mut dyn NativeHost,
        failure: &mut Panic,
    ) -> Option<(UnwindWork, Site, Vec<StackEntry>)> {
        loop {
            let program = host.program();
            let frame = self.frames.last()?;
            let pc = self.caller.map_or(frame.pc, |caller| caller.call_pc);
            let site = self
                .caller
                .map_or(self.failure_site, |_| site(program, frame.body, pc));
            let cursor = self.cursor.get_or_insert_with(|| {
                let unstarted = self.entry_frame == Some(self.frames.len());
                unwind_cursor(
                    program,
                    frame,
                    self.caller,
                    self.return_plan.take(),
                    pc,
                    unstarted,
                )
            });
            if let Some(scope) = self.scopes.last()
                && scope.frame_depth == self.frames.len()
                && cursor
                    .entries
                    .as_slice()
                    .first()
                    .is_none_or(|drop| scope.entry_owners.contains(&drop.slot))
            {
                return Some((UnwindWork::Scope(scope.key), site, self.trace(program)));
            }
            let mut leaves = if let Some(drop) = cursor.entries.next() {
                let mut vacancies = Vec::new();
                cursor.vacancies.retain(|place| {
                    if place.root == Root::Local(drop.slot) {
                        vacancies.push(*place);
                        false
                    } else {
                        true
                    }
                });
                retire_vacancies(&mut self.frames, vacancies, host, site, failure);
                owned_plan(
                    self.take(drop.slot),
                    &program.world,
                    &drop.moved,
                    drop.holds_resource,
                )
            } else if let Some(retiring) = cursor.retiring.take() {
                argument_plan(self.take(retiring), &program.world)
            } else {
                retire_vacancies(
                    &mut self.frames,
                    std::mem::take(&mut cursor.vacancies),
                    host,
                    site,
                    failure,
                );
                let frame = self.frames.last_mut().expect("an unwinding frame");
                frame.slots.clear();
                frame.captures.clear();
                let leaves = retired_leaves(&program.world);
                if !leaves.is_empty() {
                    return Some((UnwindWork::Leaves(leaves), site, self.trace(program)));
                }
                let frame = self.frames.pop().expect("an unwinding frame");
                self.caller = frame.caller;
                self.cursor = None;
                if let Some(owner) = frame.ownership {
                    owner.retire(host.depth());
                }
                continue;
            };
            leaves.extend(retired_leaves(&program.world));
            if !leaves.is_empty() {
                return Some((UnwindWork::Leaves(leaves), site, self.trace(program)));
            }
        }
    }

    fn trace(&self, program: &Program) -> Vec<StackEntry> {
        let mut stack = self.base_stack.clone();
        for frame in &self.frames {
            if let Some(caller) = frame.caller {
                push_call(&mut stack, program, frame.body, caller.body, caller.call_pc);
            }
        }
        stack
    }

    fn take(&mut self, reg: Reg) -> Value {
        take_slot(&mut self.frames.last_mut().expect("an unwinding frame").slots[reg as usize])
    }
}

fn scope_leaves(values: Vec<Value>, program: &Program) -> Leaves {
    let mut leaves = Leaves::new();
    for value in values {
        leaves.extend(cleanup_plan(value, &program.world, &[]));
        leaves.extend(retired_leaves(&program.world));
    }
    leaves
}

fn unwind_cursor(
    program: &Program,
    frame: &NativeContinuationFrame,
    caller: Option<NativeCaller>,
    return_plan: Option<u32>,
    pc: u32,
    unstarted: bool,
) -> UnwindCursor {
    let body = program.body(frame.body);
    if unstarted {
        let entries: Vec<_> = body
            .params
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, param)| param.owns_linear())
            .map(|(reg, param)| {
                CleanupDrop::intact(reg as u32, param.ownership == OwnershipClass::Resource)
            })
            .collect();
        return UnwindCursor {
            entries: entries.into_iter(),
            retiring: None,
            vacancies: Vec::new(),
        };
    }
    let plan = return_plan.unwrap_or_else(|| {
        let plan = body.unwind[pc as usize];
        if caller.is_some() {
            program.suspended_plan(frame.body, pc)
        } else {
            plan
        }
    });
    let plan = &program.cleanups[plan as usize];
    UnwindCursor {
        entries: plan.entries.clone().into_iter(),
        retiring: plan.retiring,
        vacancies: plan.vacancies.clone(),
    }
}

fn abandoned_captures(frame: &mut NativeContinuationFrame, program: &Program) -> Leaves {
    let declarations = &program.body(frame.body).captures;
    frame
        .captures
        .iter_mut()
        .zip(declarations)
        .rev()
        .filter(|(_, declaration)| declaration.ownership.is_linear())
        .flat_map(|(capture, declaration)| {
            owned_plan(
                capture.take(),
                &program.world,
                &[],
                declaration.ownership == OwnershipClass::Resource,
            )
        })
        .collect()
}

fn retire_vacancies(
    frames: &mut [NativeContinuationFrame],
    places: Vec<Place>,
    host: &dyn NativeHost,
    site: Site,
    failure: &mut Panic,
) {
    for place in places {
        if let Err(error) = retire_vacancy(frames, host.program(), place) {
            let mut suppressed = host.raise(site.0, site.1, error.to_string());
            suppressed.stack.clone_from(&failure.stack);
            failure.suppress(*suppressed);
        }
    }
}

fn retire_vacancy(
    frames: &mut [NativeContinuationFrame],
    program: &Program,
    place: Place,
) -> Result<(), PlaceError> {
    let index = frames.len() - 1;
    let steps = program.paths[place.path as usize]
        .iter()
        .map(|projection| {
            Some(match *projection {
                Proj::Field(field) => PlaceStep::Field(field),
                Proj::Payload(variant, field) => PlaceStep::Payload(variant, field),
                Proj::Index(reg) => {
                    let Value::Int(index) = slot_value(frames, index, reg)? else {
                        return None;
                    };
                    PlaceStep::Index(index)
                }
                Proj::Key(reg) => PlaceStep::Key(MapKey::of(&slot_value(frames, index, reg)?)?),
                Proj::Slice(reg) => PlaceStep::Slice(SliceRequest::from_value(
                    &slot_value(frames, index, reg)?,
                    program.world.range,
                )?),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(PlaceError::Vacancy)?;
    let frame = &mut frames[index];
    match place.root {
        Root::Local(reg) => {
            let slot = &mut frame.slots[reg as usize];
            if !matches!(slot, NativeSlot::Owned(_)) {
                return Err(PlaceError::Vacancy);
            }
            if let NativeSlot::Owned(NativeObject::Cell(cell)) = slot {
                return cell.borrow_mut().retire_vacancy(&steps);
            }
            let mut value = take_slot(slot);
            let result = value.retire_vacancy(&steps);
            *slot = NativeSlot::Owned(NativeObject::from_value(value));
            result
        }
        Root::Capture(index) => match &mut frame.captures[index as usize] {
            Capture::Snapshot(value) => value.retire_vacancy(&steps),
            Capture::Cell(cell) => cell.borrow_mut().retire_vacancy(&steps),
        },
    }
}

fn slot_value(
    frames: &[NativeContinuationFrame],
    mut frame: usize,
    mut register: Reg,
) -> Option<Value> {
    loop {
        match frames.get(frame)?.slots.get(register as usize)? {
            NativeSlot::Owned(object) => return Some(object.clone().into_value()),
            NativeSlot::Scalar(scalar) => return Some(scalar.into_guest()),
            NativeSlot::Borrowed { frame: owner, reg } => (frame, register) = (*owner, *reg),
            NativeSlot::BorrowedPlace { frame, reg, path } => {
                let NativeSlot::Owned(owner) = frames.get(*frame)?.slots.get(*reg as usize)? else {
                    return None;
                };
                return owner.clone().into_value().copy_selected(path);
            }
            NativeSlot::Uninit | NativeSlot::Opaque => return None,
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
        NativeSlot::Borrowed { .. } | NativeSlot::BorrowedPlace { .. } | NativeSlot::Opaque => {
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
