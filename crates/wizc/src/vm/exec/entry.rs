use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::authority::Launch;
use crate::check::Checked;
use crate::check::types::FnId;
use crate::execution::{CallAdmission, CallDepth, ExecutionProfile, FailureSite};
#[cfg(not(target_family = "wasm"))]
use crate::foreign::native::libraries::Refusal;
use crate::interp::StackEntry;
use crate::interp::heap::{self, FrameContext, TaskActivation, TaskContext};
use crate::interp::value::{Heap, TaskKey, TaskResult, Value};
use crate::vm::code::Program;

use super::tasks::{SchedulerTaskHandle, Task, TaskState};
use super::{FUEL, Frame, MainState, Site, Slot, Teardown, Trap, Vm};

impl<'program> Vm<'program> {
    pub fn new(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
    ) -> Result<Self, crate::interp::ExecutionError> {
        Self::new_with_profile(program, checked, driver, ExecutionProfile::default())
    }

    pub fn new_with_profile(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        if !crate::vm::belongs_to(program, checked) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        Self::start(program, driver, profile)
    }

    /// A machine for a program that stands alone: one decoded and verified from an image.
    pub(crate) fn start(
        program: &'program Program,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        driver.begin_execution(profile)?;
        Ok(Self::new_validated_with_profile(program, driver, profile))
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn new_native(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        native: &'program crate::native::NativeProgram,
    ) -> Result<Self, crate::interp::ExecutionError> {
        Self::new_native_with_profile(
            program,
            checked,
            driver,
            native,
            ExecutionProfile::default(),
        )
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn new_native_with_profile(
        program: &'program Program,
        checked: &'program Checked,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        native: &'program crate::native::NativeProgram,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        if !native.belongs_to(program) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        let mut vm = Self::new_with_profile(program, checked, driver, profile)?;
        vm.native = Some(native);
        Ok(vm)
    }

    /// [`Self::start`] on the native tier lowered from the same program.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn start_native(
        program: &'program Program,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        native: &'program crate::native::NativeProgram,
        profile: ExecutionProfile,
    ) -> Result<Self, crate::interp::ExecutionError> {
        if !native.belongs_to(program) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        let mut vm = Self::start(program, driver, profile)?;
        vm.native = Some(native);
        Ok(vm)
    }

    pub fn bound_matrix(
        &mut self,
        options: crate::vm::fault_matrix::MatrixOptions,
    ) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if self.native.is_some() {
            return Err("native execution does not provide matrix step accounting".to_string());
        }
        if self.matrix_control.is_some() {
            return Err("matrix quota is already configured".to_string());
        }
        self.matrix_control = Some(crate::vm::fault_matrix::Control::new(options)?);
        self.instrumented = true;
        Ok(())
    }

    pub(in crate::vm) fn bound_matrix_aggregate(
        &mut self,
        options: crate::vm::fault_matrix::MatrixOptions,
        ordinary: u64,
        cleanup: u64,
    ) -> Result<(), String> {
        self.bound_matrix(options)?;
        self.matrix_control = Some(crate::vm::fault_matrix::Control::aggregate(
            options, ordinary, cleanup,
        )?);
        Ok(())
    }

    pub fn matrix_usage(&self) -> Option<crate::vm::fault_matrix::MatrixUsage> {
        self.matrix_control
            .as_ref()
            .map(crate::vm::fault_matrix::Control::usage)
    }

    pub fn matrix_refusal(&self) -> Option<&crate::vm::fault_matrix::MatrixLimit> {
        self.matrix_control
            .as_ref()
            .and_then(crate::vm::fault_matrix::Control::refusal)
    }

    pub fn enable_coverage(&mut self) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if self.native.is_some() {
            return Err("native execution does not provide bytecode coverage".to_string());
        }
        if !self.program.has_failure_metadata() {
            return Err("compiler failure metadata is unavailable for coverage".to_string());
        }
        crate::vm::verify::verify(self.program).map_err(|error| error.to_string())?;
        if self.coverage.is_some() {
            return Err("coverage is already enabled".to_string());
        }
        if !self.unfinished_bodies().is_empty() {
            return Err("coverage requires quiescent execution before a new session".to_string());
        }
        self.coverage = Some(crate::vm::coverage::Collector::new(self.program));
        self.instrumented = true;
        Ok(())
    }

    pub fn take_coverage(
        &mut self,
        checked: &Checked,
        units: &[crate::interp::ModuleUnit<'_>],
    ) -> Result<Option<crate::vm::coverage::Report>, crate::interp::ExecutionError> {
        if self.coverage.is_none() {
            return Ok(None);
        }
        if !crate::vm::belongs_to(self.program, checked) {
            return Err(crate::interp::ExecutionError::ProgramMismatch);
        }
        crate::interp::validate_execution(checked, units)?;
        if let Some(collector) = &mut self.coverage {
            for outcome in std::mem::take(&mut self.driver.outcomes) {
                collector.host(outcome);
            }
        }
        self.driver.anchor = None;
        let unfinished_bodies = self.unfinished_bodies();
        self.instrumented = self.separations.is_some() || self.matrix_control.is_some();
        Ok(self.coverage.take().map(|collector| {
            let mut report = collector.report(self.program, units);
            report.cleanup_complete &= unfinished_bodies.is_empty();
            report.unfinished_bodies = unfinished_bodies;
            report
        }))
    }

    pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value> {
        self.call_named_fn_with(id, Vec::new())
    }

    pub(crate) fn call_named_fn_with(&mut self, id: FnId, args: Vec<Value>) -> Trap<Value> {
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
    /// left.
    pub(crate) fn resume_main(
        &mut self,
        checked: &Checked,
        from: usize,
        state: &MainState,
    ) -> Trap<MainState> {
        let (Some(main), Some(lowered)) = (checked.main_fn(), self.program.main_fn()) else {
            unreachable!("a session compiles a `main`")
        };
        let name = self.fn_name(lowered);
        let info = checked.world.fn_info(main);
        let (module, span) = (info.module, info.span);
        let body = self.program.fns[lowered.0 as usize];
        let registers = self.program.body(body).registers as usize;
        let slots = checked.tables(module).bodies[&info.body].slots as usize;
        assert!(
            info.params.is_empty(),
            "a session renders its own ambient `main`, so nothing is passed to resume"
        );
        assert!(
            state.slots.len() <= slots,
            "a resumed main cannot lose locals while its source only grows"
        );
        Rc::make_mut(&mut self.stack).push(StackEntry { name, module, span });

        let ownership = match self
            .task_mut(self.current)
            .depth
            .enter(CallAdmission::Guest)
        {
            Ok(ownership) => ownership,
            Err(refusal) => {
                let failure =
                    self.depth_failure(refusal, self.current_key(), body, FailureSite::HostEntry);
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
                self.regs[slot] = session_cell(held);
            }
        }
        self.frames.push(Frame {
            heap: FrameContext::new(self.program.body(body).reuse_capacity as usize),
            ownership,
            body,
            observed_anchor: None,
            observed_call: None,
            cleanup_observation: None,
            base: 0,
            pc: from,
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
            #[cfg(not(target_family = "wasm"))]
            native: None,
            #[cfg(not(target_family = "wasm"))]
            native_resident: false,
            #[cfg(not(target_family = "wasm"))]
            native_suppressed_pc: None,
            #[cfg(not(target_family = "wasm"))]
            native_refused: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            native_chunk: None,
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
        self.root = Some(wizexec::interp::report::root_value(
            self.program.world.caps,
            launch,
        ));
        let body = self.program.tests[index];
        let info = self.program.body(body);
        let (module, span, name) = (
            info.module,
            info.span,
            std::sync::Arc::<str>::from(info.name.as_str()),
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
                TaskState::Ready(saved)
                | TaskState::Blocked(saved, _)
                | TaskState::Waiting(saved, _) => {
                    bodies.extend(saved.frames.iter().map(|frame| frame.body.0));
                }
                TaskState::ReadyStart(pending) => bodies.push(pending.body.0),
                #[cfg(not(target_family = "wasm"))]
                TaskState::ReadyNative(pending) => bodies.push(pending.body.0),
                TaskState::Running => {}
            }
        }
        bodies
    }

    fn new_validated_with_profile(
        program: &'program Program,
        driver: &'program mut dyn crate::runtime::RuntimeDriver,
        profile: ExecutionProfile,
    ) -> Self {
        let root_heap = TaskContext::new(TaskActivation::Active);
        let observing = driver.observing();
        Self {
            _running: heap::RunningMachine::new(crate::interp::domain_layout(&program.world)),
            linear: program
                .bodies
                .iter()
                .map(|body| crate::vm::memory::LinearRegisters::of(program, body))
                .collect(),
            program,
            driver: crate::vm::coverage::Driver::new(driver),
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
            capability_state: crate::interp::builtins::CapabilityState::default(),
            root: None,
            consts: vec![None; program.consts.len()],
            literals: vec![None; program.strings.len()],
            stack: Rc::new(Vec::new()),
            frames: Vec::new(),
            regs: Vec::new(),
            tasks: vec![Some(Task {
                depth: CallDepth::new(profile),
                entry: None,
                key: TaskKey {
                    slot: 0,
                    generation: 0,
                },
                heap: Some(root_heap),
                state: TaskState::Running,
                scope: None,
                open: Vec::new(),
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
                global_cancel: false,
                deadlocked: false,
                stalled: false,
            })],
            task_generations: vec![0],
            free_tasks: BTreeSet::new(),
            scopes: Vec::new(),
            free_scopes: BTreeSet::new(),
            next_channel: 0,
            shadows_kept: false,
            host_ops: BTreeMap::new(),
            current: 0,
            ready: VecDeque::new(),
            ready_queued: vec![false],
            schedule_event: 0,
            next_observation_wait: 0,
            fuel: FUEL,
            const_frames: 0,
            saved_main: None,
            unwind: None,
            dirty: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            components: crate::foreign::component::Components::default(),
            #[cfg(not(target_family = "wasm"))]
            natives: super::binding::Natives::default(),
            root_failure: None,
            terminating: false,
            termination_owner: None,
            interrupted: None,
            global_exit: None,
            global_suppressed: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            native: None,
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

fn session_cell(held: Slot) -> Slot {
    match held {
        Slot::Int(value) => Slot::Cell(Heap::new(RefCell::new(Value::Int(value)))),
        Slot::Float(value) => Slot::Cell(Heap::new(RefCell::new(Value::Float(value)))),
        Slot::Bool(value) => Slot::Cell(Heap::new(RefCell::new(Value::Bool(value)))),
        Slot::Unit => Slot::Cell(Heap::new(RefCell::new(Value::Unit))),
        Slot::Direct(value) => Slot::Cell(Heap::new(RefCell::new(value))),
        #[cfg(not(target_family = "wasm"))]
        Slot::Native(value) => Slot::Cell(Heap::new(RefCell::new(value.into_value()))),
        Slot::Uninit => Slot::Uninit,
        Slot::Cell(_) => unreachable!("session state stores values, not runtime cells"),
        Slot::Borrowed(_) | Slot::BorrowedPlace { .. } => {
            unreachable!("session state stores values, not runtime borrows")
        }
    }
}
