use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use wizexec::authority::Launch;
use wizexec::execution::{CallAdmission, CallDepth, ExecutionProfile, FailureSite, GuestMemory};
#[cfg(not(target_family = "wasm"))]
use wizexec::foreign::native::libraries::Refusal;
use wizexec::interp::ConstantCache;
use wizexec::interp::StackEntry;
use wizexec::interp::heap::{self, FrameContext, TaskActivation, TaskContext};
use wizexec::interp::value::{Heap, TaskKey, TaskResult, Value};
use wizir::code::Program;
use wizir::ids::{FnId, ModuleId};
use wizir::span::Span;

use super::frames::FramePermit;
use super::tasks::{SchedulerTaskHandle, Task, TaskState};
use super::{FUEL, Frame, MainState, Site, Slot, Teardown, Trap, Vm};

/// Room for implicit closes when the guest itself has none.
const CLOSE_HEADROOM: u64 = 64 << 10;

impl<'program> Vm<'program> {
    /// A machine for a program that stands alone: one decoded and verified from an image.
    pub fn start(
        program: &'program Program,
        driver: &'program mut dyn wizexec::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, wizexec::interp::ExecutionError> {
        driver.begin_execution(profile)?;
        Ok(Self::new_validated_with_profile(program, driver, profile))
    }

    pub fn program(&self) -> &'program Program {
        self.program
    }

    pub fn bound_matrix(&mut self, options: crate::matrix::MatrixOptions) -> Result<(), String> {
        if self.matrix_control.is_some() {
            return Err("matrix quota is already configured".to_string());
        }
        self.matrix_control = Some(crate::matrix::Control::new(options)?);
        self.instrumented = true;
        Ok(())
    }

    pub fn bound_matrix_aggregate(
        &mut self,
        options: crate::matrix::MatrixOptions,
        ordinary: u64,
        cleanup: u64,
    ) -> Result<(), String> {
        self.bound_matrix(options)?;
        self.matrix_control = Some(crate::matrix::Control::aggregate(
            options, ordinary, cleanup,
        )?);
        Ok(())
    }

    pub fn matrix_usage(&self) -> Option<crate::matrix::MatrixUsage> {
        self.matrix_control
            .as_ref()
            .map(crate::matrix::Control::usage)
    }

    pub fn matrix_refusal(&self) -> Option<&crate::matrix::MatrixLimit> {
        self.matrix_control
            .as_ref()
            .and_then(crate::matrix::Control::refusal)
    }

    pub fn enable_coverage(&mut self) -> Result<(), String> {
        if !self.program.has_failure_metadata() {
            return Err("compiler failure metadata is unavailable for coverage".to_string());
        }
        wizir::verify::verify(self.program).map_err(|error| error.to_string())?;
        if self.coverage.is_some() {
            return Err("coverage is already enabled".to_string());
        }
        if !self.unfinished_bodies().is_empty() {
            return Err("coverage requires quiescent execution before a new session".to_string());
        }
        self.coverage = Some(crate::coverage::Collector::new(self.program));
        self.instrumented = true;
        Ok(())
    }

    pub fn take_coverage(&mut self) -> Option<crate::coverage::Report> {
        let collector = self.coverage.as_mut()?;
        for outcome in std::mem::take(&mut self.driver.outcomes) {
            collector.host(outcome);
        }
        self.driver.anchor = None;
        let unfinished_bodies = self.unfinished_bodies();
        self.instrumented = self.separations.is_some() || self.matrix_control.is_some();
        self.coverage.take().map(|collector| {
            let mut report = collector.report(self.program);
            report.cleanup_complete &= unfinished_bodies.is_empty();
            report.unfinished_bodies = unfinished_bodies;
            report
        })
    }

    pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value> {
        self.call_named_fn_with(id, Vec::new())
    }

    pub fn call_named_fn_with(&mut self, id: FnId, args: Vec<Value>) -> Trap<Value> {
        let name = self.fn_name(id);
        let info = self.program.world.fn_info(id);
        let (module, span) = (info.module, info.span);
        let body = self.program.fns[id.0 as usize];
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
        let result = self.run_root(body, args);
        Rc::make_mut(&mut self.stack).pop();
        result
    }

    /// One session entry: a session's `main` only grows at the end and slots follow
    /// declaration order, so the new instructions are a suffix run on the locals the last entry
    /// left; `slots` is how many locals the checked `main` declares.
    pub fn resume_main(
        &mut self,
        from: usize,
        state: &MainState,
        slots: usize,
        module: ModuleId,
        span: Span,
    ) -> Trap<MainState> {
        let Some(lowered) = self.program.main_fn() else {
            unreachable!("a session compiles a `main`")
        };
        let name = self.fn_name(lowered);
        let body = self.program.fns[lowered.0 as usize];
        let registers = self.program.body(body).registers as usize;
        if let Some(memory) = &state.memory {
            if memory.limit() != self.memory.limit() {
                return Err(self.raise_boxed(
                    module,
                    span,
                    "a resumed session must keep its memory limit".into(),
                ));
            }
            self.memory = memory.clone();
        }
        assert!(
            state.slots.len() <= slots,
            "a resumed main cannot lose locals while its source only grows"
        );
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });

        let depth = self
            .task_mut(self.current)
            .depth
            .enter(CallAdmission::Guest);
        let FramePermit {
            ownership,
            memory,
            mut cells,
        } = match self.admit_frame(body, 0, depth, FailureSite::HostEntry, &[]) {
            Ok(permit) => permit,
            Err(failure) => {
                Rc::make_mut(&mut self.stack).pop();
                return Err(failure);
            }
        };
        self.fuel = self.fuel.saturating_sub(1);
        self.restore_main_registers(state, registers);
        for &slot in &self.program.body(body).cells {
            let slot = slot as usize;
            if slot < state.slots.len() {
                let held = std::mem::replace(&mut self.regs[slot], Slot::Uninit);
                self.regs[slot] = session_cell(held, &mut cells);
            }
        }
        self.frames.push(Frame {
            #[cfg(feature = "type-oracle")]
            written: None,
            heap: FrameContext::new(self.program.body(body).reuse_capacity as usize),
            memory: Some(memory),
            cells,
            ownership,
            body,
            observed_anchor: None,
            observed_call: None,
            cleanup_observation: None,
            base: 0,
            pc: from,
            ran: from,
            dst: 0,
            caller_base: usize::MAX,
            captures: Vec::new(),
            writebacks: 0,
            named: false,
            cache_const: None,
            persistent_slots: Some(slots),
            cleanup: None,
            deferred: None,
            entry_params: None,
            plan: 0,
            taken: Vec::new(),
            call_site: Site { module, span },
        });
        let result = self.run_scheduled(Site { module, span });
        Rc::make_mut(&mut self.stack).pop();
        result?;
        Ok(self
            .saved_main
            .take()
            .expect("a resumed main returns its logical locals"))
    }

    /// Takes the launch's component sources and opens the libraries of its bindings.
    #[cfg(not(target_family = "wasm"))]
    pub fn link(&mut self, launch: &Launch) -> Result<(), Refusal> {
        if let Some(sources) = launch.components() {
            self.set_components(sources.clone());
        }
        self.link_bindings(launch)
    }

    pub fn call_test_launched(&mut self, index: usize, launch: &Launch) -> Trap<()> {
        self.root = Some(wizexec::interp::report::root_value(launch));
        let body = self.program.tests[index];
        let info = self.program.body(body);
        let (module, span, name) = (
            info.module,
            info.span,
            std::sync::Arc::<str>::from(format!("test \"{}\"", info.name)),
        );
        #[cfg(not(target_family = "wasm"))]
        if let Err(refusal) = self.link(launch) {
            return Err(self.raise_boxed(
                module,
                span,
                format!("error[{}]: {}", refusal.code, refusal.message),
            ));
        }
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });
        let result = self.run_root(body, Vec::new());
        Rc::make_mut(&mut self.stack).pop();
        result.map(|_| ())
    }

    pub(super) fn unfinished_bodies(&self) -> Vec<u32> {
        let mut bodies: Vec<_> = self.frames.iter().map(|frame| frame.body.0).collect();
        for task in self.tasks.iter().flatten() {
            match &task.state {
                TaskState::Ready(saved) | TaskState::Blocked(saved, _) => {
                    bodies.extend(saved.frames.iter().map(|frame| frame.body.0));
                }
                TaskState::ReadyStart(pending) => bodies.push(pending.body.0),
                TaskState::Running => {}
            }
        }
        bodies
    }

    fn new_validated_with_profile(
        program: &'program Program,
        driver: &'program mut dyn wizexec::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Self {
        let root_heap = TaskContext::new(TaskActivation::Active);
        let observing = driver.observing();
        Self {
            _running: heap::RunningMachine::new(heap::DomainLayout::for_world(&program.world)),
            memory: GuestMemory::new(profile.max_memory()),
            close_frames: GuestMemory::new(profile.max_memory() + CLOSE_HEADROOM),
            linear: program
                .bodies
                .iter()
                .map(|body| wizir::memory::LinearRegisters::of(program, body))
                .collect(),
            program,
            driver: crate::coverage::Driver::new(driver),
            coverage: None,
            observed_dispatch: None,
            separations: observing.then(heap::SeparationWatch::new),
            _separation_pause: heap::SeparationPause::new(),
            separation_origin: None,
            instrumented: observing,
            fn_names: vec![None; program.fns.len()],
            closure_name: std::sync::Arc::from("fn(..)"),
            spare_args: Vec::new(),
            dispatched: heap::tracking().then(heap::Instructions::default),
            matrix_control: None,
            capability_state: wizexec::interp::builtins::CapabilityState::default(),
            root: None,
            consts: ConstantCache::new(program.consts.len()),
            literals: vec![None; program.strings.len()],
            stack: Rc::new(Vec::new()),
            frames: Vec::new(),
            regs: Vec::new(),
            tasks: wizexec::scheduler::TaskSlots::new(Task {
                depth: CallDepth::new(profile),
                entry: None,
                _record: None,
                key: TaskKey {
                    slot: 0,
                    generation: 0,
                },
                heap: root_heap,
                state: TaskState::Running,
                scope: None,
                open: Vec::new(),
                detached: VecDeque::new(),
                joiners: VecDeque::new(),
                child_slot: 0,
                resume: None,
                pending_op: None,
                observation_wait: 0,
                handle: SchedulerTaskHandle::Heap(Heap::new(RefCell::new(TaskResult::Running(
                    TaskKey {
                        slot: 0,
                        generation: 0,
                    },
                )))),
                cancelling: false,
                deadlocked: false,
                stalled: false,
            }),
            scopes: Vec::new(),
            free_scopes: BTreeSet::new(),
            next_channel: 0,
            shadows_kept: false,
            host_ops: BTreeMap::new(),
            current: 0,
            ready: wizexec::scheduler::Ready::default(),
            next_observation_wait: 0,
            fuel: FUEL,
            checkpoint_due: None,
            const_frames: 0,
            saved_main: None,
            unwind: None,
            dirty: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            components: wizcomp::Components::default(),
            #[cfg(not(target_family = "wasm"))]
            natives: super::binding::Natives::default(),
            global_exit: None,
            teardown: Teardown(TaskContext::new(TaskActivation::Inactive)),
        }
    }

    fn restore_main_registers(&mut self, state: &MainState, registers: usize) {
        self.regs = state
            .slots
            .iter()
            .map(|slot| match slot {
                Some(value) => Slot::from_value(value.clone()),
                None => Slot::Uninit,
            })
            .collect();
        self.regs.resize_with(registers, || Slot::Uninit);
    }
}

fn session_cell(held: Slot, cells: &mut heap::Nodes<RefCell<Value>>) -> Slot {
    let value = match held {
        Slot::Int(value) => Value::Int(value),
        Slot::Float(value) => Value::Float(value),
        Slot::Bool(value) => Value::Bool(value),
        Slot::Unit => Value::Unit,
        Slot::Direct(value) => value,
        Slot::Uninit => return Slot::Uninit,
        Slot::Cell(_) => unreachable!("session state stores values, not runtime cells"),
        Slot::Borrowed(_) | Slot::BorrowedWindow(_) | Slot::BorrowedPlace { .. } => {
            unreachable!("session state stores values, not runtime borrows")
        }
    };
    Slot::Cell(
        cells
            .take()
            .expect("a resumed local has a reserved cell")
            .fill(RefCell::new(value)),
    )
}
