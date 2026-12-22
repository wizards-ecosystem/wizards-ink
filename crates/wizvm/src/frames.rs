use std::cell::RefCell;
use std::rc::Rc;

use crate::coverage::{Outcome, Phase};
use wizexec::execution::{
    CallAdmission, CallOwnership, CallableIdentity, DepthRefusal, FailureCause, FailureSite,
    MemoryCharge, MemoryLimit, ResourceLimit,
};
use wizexec::interp::heap::{FrameContext, Nodes};
use wizexec::interp::value::{Capture, Heap, TaskKey, Value};
use wizexec::interp::{Panic, heap};
use wizir::code::{BodyId, Reg, Root};
use wizir::ids::ConstId;

use super::{Frame, MainState, Ret, Site, Slot, Trap, Vm};

pub(super) struct FramePermit {
    pub ownership: CallOwnership,
    pub memory: MemoryCharge,
    pub cells: Nodes<RefCell<Value>>,
}

impl Vm<'_> {
    pub(super) fn enter_const(
        &mut self,
        id: ConstId,
        dst: Reg,
        caller_base: usize,
        site: Site,
    ) -> Trap<()> {
        self.push_frame(
            self.program.consts[id.0 as usize],
            Vec::new(),
            Vec::new(),
            Ret {
                dst,
                caller_base,
                writebacks: 0,
                named: false,
                cache_const: Some(id),
            },
            site,
            CallAdmission::Synthetic,
        )
    }

    pub(super) fn push_frame(
        &mut self,
        body: BodyId,
        args: Vec<Value>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<()> {
        let args = args.into_iter().map(Slot::from_value).collect();
        self.push_frame_slots(body, args, captures, ret, site, admission)
    }

    pub(super) fn push_frame_slots(
        &mut self,
        body: BodyId,
        args: Vec<Slot>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        admission: CallAdmission,
    ) -> Trap<()> {
        let failure_site = if ret.caller_base == usize::MAX && !self.entering_dirty() {
            FailureSite::HostEntry
        } else {
            site.into()
        };
        let depth = self.task_mut(self.current).depth.enter(admission);
        let host_args = if ret.caller_base == usize::MAX && admission == CallAdmission::Guest {
            args.as_slice()
        } else {
            &[]
        };
        let permit = self.admit_frame(body, captures.len(), depth, failure_site, host_args);
        if admission == CallAdmission::Guest {
            let anchor = if ret.caller_base == usize::MAX {
                Some(crate::coverage::CodeAnchor {
                    body: body.0,
                    pc: None,
                })
            } else {
                self.frames.last().and_then(|frame| frame.observed_anchor)
            };
            if let (Some(collector), Some(anchor)) = (&mut self.coverage, anchor) {
                collector.observe(
                    anchor,
                    wizir::code::FailureSiteKind::ResourceLimit,
                    Phase::Boundary,
                    if permit.is_err() {
                        Outcome::Failed
                    } else {
                        Outcome::Clear
                    },
                );
            }
        }
        if permit.is_ok() && admission != CallAdmission::Synthetic {
            self.fuel = self.fuel.saturating_sub(1);
        }
        let result = self.push_owned_frame(body, args, captures, ret, site, permit);
        if admission == CallAdmission::Cleanup {
            let frame = self.frames.last_mut().expect("close frame");
            frame.observed_call = None;
            frame.ownership = CallOwnership::Cleanup;
        }
        result
    }

    pub(super) fn push_owned_frame(
        &mut self,
        body: BodyId,
        mut args: Vec<Slot>,
        captures: Vec<Capture>,
        ret: Ret,
        site: Site,
        permit: Trap<FramePermit>,
    ) -> Trap<()> {
        let (ownership, memory, cells, result) = match permit {
            Ok(FramePermit {
                ownership,
                memory,
                cells,
            }) => (ownership, Some(memory), cells, Ok(())),
            Err(failure) => (CallOwnership::Refused, None, Nodes::default(), Err(failure)),
        };
        let Ret {
            dst,
            caller_base,
            writebacks,
            named,
            cache_const,
        } = ret;
        let info = self.program.body(body);
        let base = self.regs.len();
        let entry_params = Some(args.len());
        let registers = if memory.is_some() {
            info.registers as usize
        } else {
            args.len()
        };
        let admitted = memory.is_some();
        self.regs.resize_with(base + registers, || Slot::Uninit);
        if cache_const.is_some() {
            self.const_frames += 1;
        }
        self.frames.push(Frame {
            #[cfg(feature = "type-oracle")]
            written: None,
            heap: FrameContext::new(info.reuse_capacity as usize),
            memory,
            cells,
            ownership,
            body,
            observed_anchor: None,
            observed_call: if self.coverage.is_some() && caller_base != usize::MAX {
                self.frames.last().and_then(|frame| frame.observed_anchor)
            } else {
                None
            },
            cleanup_observation: None,
            base,
            pc: 0,
            ran: 0,
            dst,
            caller_base,
            captures,
            writebacks,
            named,
            cache_const,
            persistent_slots: None,
            cleanup: None,
            deferred: None,
            entry_params,
            plan: 0,
            taken: Vec::new(),
            call_site: site,
        });
        for (index, slot) in args.drain(..).enumerate() {
            let index = index as u32;
            if admitted && info.cells.binary_search(&index).is_ok() {
                let value = self.materialize(slot);
                self.write_slot_value(base, index, value);
            } else if info.typing.scalar[index as usize] && slot.is_borrowed() {
                // A scalar parameter owns its value, so no loan of a caller's slot outlives entry.
                self.regs[base + index as usize] = Slot::from_value(self.materialize(slot));
            } else {
                self.regs[base + index as usize] = slot;
            }
        }
        self.spare_args = args;
        result
    }

    pub(super) fn depth_failure(
        &self,
        refusal: DepthRefusal,
        task: TaskKey,
        body: BodyId,
        site: FailureSite,
    ) -> Box<Panic> {
        self.limit_failure(refusal.at(task, site, self.callee_identity(body)))
    }

    pub(super) fn admit_frame(
        &mut self,
        body: BodyId,
        captures: usize,
        depth: Result<CallOwnership, DepthRefusal>,
        site: FailureSite,
        host_args: &[Slot],
    ) -> Trap<FramePermit> {
        let task = self.current_key();
        let ownership = depth.map_err(|refusal| self.depth_failure(refusal, task, body, site))?;
        let registers = self.program.body(body).registers as usize;
        let bytes = size_of::<Frame>()
            .saturating_add(registers.saturating_mul(size_of::<Slot>()))
            .saturating_add(captures.saturating_mul(size_of::<Capture>()));
        if matches!(&ownership, CallOwnership::Cleanup) {
            return match self.close_frames.reserve(task, bytes) {
                Ok(memory) => Ok(FramePermit {
                    ownership,
                    memory,
                    cells: Nodes::default(),
                }),
                Err(refusal) => Err(self.limit_failure(
                    MemoryLimit {
                        limit: self.memory.limit(),
                        attempted: self.memory.live() + refusal.attempted,
                        task,
                    }
                    .at(site, self.callee_identity(body)),
                )),
            };
        }
        let cells = self.program.body(body).cells.len();
        let reserve = || {
            let memory = self.memory.reserve(task, bytes)?;
            let cells = Heap::<RefCell<Value>>::reserve_nodes(&self.memory, task, cells)?;
            for arg in host_args {
                if let Slot::Direct(value) = arg {
                    value.admit_host(&self.memory, task)?;
                }
            }
            Ok::<_, MemoryLimit>((memory, cells))
        };
        match reserve() {
            Ok((memory, cells)) => Ok(FramePermit {
                ownership,
                memory,
                cells,
            }),
            Err(refusal) => {
                ownership.retire(&mut self.task_mut(self.current).depth);
                Err(self.limit_failure(refusal.at(site, self.callee_identity(body))))
            }
        }
    }

    fn callee_identity(&self, body: BodyId) -> CallableIdentity {
        let info = self.program.body(body);
        CallableIdentity {
            module: info.module,
            span: info.span,
            name: info.name.clone(),
        }
    }

    pub(super) fn allocation_failure(&self, refusal: MemoryLimit, site: Site) -> Box<Panic> {
        let body = self
            .frames
            .last()
            .expect("a guest allocation has a frame")
            .body;
        self.limit_failure(refusal.at(site.into(), self.callee_identity(body)))
    }

    fn limit_failure(&self, cause: ResourceLimit) -> Box<Panic> {
        let info = &cause.callee;
        let (module, span) = match cause.site {
            FailureSite::Source { module, span } => (module, span),
            FailureSite::HostEntry => (info.module, info.span),
        };
        let mut failure = self.raise_boxed(module, span, cause.to_string());
        failure.unwind_module = info.module;
        failure.unwind_span = info.span;
        failure.cause = FailureCause::ResourceLimit(cause);
        failure
    }

    pub(super) fn write_slot(&mut self, base: usize, reg: Reg, held: Slot) {
        let cell = self.frames.last().is_some_and(|frame| {
            frame.base == base
                && self
                    .program
                    .body(frame.body)
                    .cells
                    .binary_search(&reg)
                    .is_ok()
        });
        if cell {
            let value = self.materialize(held);
            let entry = &mut self.regs[base + reg as usize];
            if let Slot::Cell(cell) = entry {
                *cell.borrow_mut() = value;
                return;
            }
            let frame = self
                .frames
                .last_mut()
                .expect("a cell belongs to an active frame");
            let cell = if matches!(&frame.ownership, CallOwnership::Cleanup) {
                Heap::new(RefCell::new(value))
            } else {
                frame
                    .cells
                    .take()
                    .expect("a declared cell has one reserved node")
                    .fill(RefCell::new(value))
            };
            *entry = Slot::Cell(cell);
            return;
        }
        let entry = &mut self.regs[base + reg as usize];
        *entry = held;
    }

    pub(super) fn read_reg(&self, base: usize, reg: Reg) -> Value {
        self.read_absolute(base + reg as usize)
    }

    pub(super) fn clone_absolute_slot(&self, slot: usize) -> Slot {
        match self.resolved_slot(slot) {
            Slot::Int(value) => Slot::Int(*value),
            Slot::Float(value) => Slot::Float(*value),
            Slot::Bool(value) => Slot::Bool(*value),
            Slot::Unit => Slot::Unit,
            Slot::Direct(value) | Slot::BorrowedWindow(value) => Slot::Direct(value.clone()),
            Slot::Cell(cell) => Slot::from_value(cell.borrow().clone()),
            Slot::BorrowedPlace { owner, path } => {
                Slot::from_value(self.read_borrowed_place(*owner, path))
            }
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
            Slot::Uninit => unreachable!("the checker guarantees definite assignment"),
        }
    }

    pub(super) fn read_borrowed_place(
        &self,
        owner: usize,
        path: &[wizexec::interp::value::ValueProjection],
    ) -> Value {
        self.available_borrowed_place(owner, path)
            .expect("a verified field borrow reaches its live selected value")
    }

    pub(super) fn available_borrowed_place(
        &self,
        owner: usize,
        path: &[wizexec::interp::value::ValueProjection],
    ) -> Option<Value> {
        match self.resolved_slot(owner) {
            Slot::Direct(value) | Slot::BorrowedWindow(value) => value.copy_selected(path),
            Slot::Cell(cell) => cell.borrow().copy_selected(path),
            _ => None,
        }
    }

    pub(super) fn borrow_reg(&mut self, base: usize, dst: Reg, src: Reg) {
        let source = self.resolved_slot_index(base + src as usize);
        let loan = match &self.regs[source] {
            Slot::BorrowedPlace { owner, path } => Slot::BorrowedPlace {
                owner: *owner,
                path: path.clone(),
            },
            _ => Slot::Borrowed(source),
        };
        self.regs[base + dst as usize] = loan;
    }

    pub(super) fn borrow_place(
        &mut self,
        base: usize,
        dst: Reg,
        src: Reg,
        path: u32,
        site: Site,
    ) -> Trap<()> {
        let projections = &self.program.paths[path as usize];
        let mut fields = Vec::new();
        let mut owner = base + src as usize;
        loop {
            match &self.regs[owner] {
                Slot::Borrowed(parent) => owner = *parent,
                Slot::BorrowedPlace {
                    owner: parent,
                    path: prefix,
                } => {
                    let mut combined = prefix.clone();
                    combined.append(&mut fields);
                    fields = combined;
                    owner = *parent;
                }
                _ => break,
            }
        }
        fields = self.resolve_projection_slot(owner, &fields, projections, base, site)?;
        let loan = if matches!(
            fields.last(),
            Some(wizexec::interp::value::ValueProjection::Slice(..))
        ) {
            let select = |value: &Value| {
                value
                    .try_select(&fields, |bytes| {
                        self.memory.reserve(self.current_key(), bytes).map(Some)
                    })
                    .map(|window| window.expect("a validated slice has a window").into_owned())
                    .map_err(|limit| self.allocation_failure(limit, site))
            };
            Slot::BorrowedWindow(match self.resolved_slot(owner) {
                Slot::Direct(value) | Slot::BorrowedWindow(value) => select(value)?,
                Slot::Cell(cell) => select(&cell.borrow())?,
                _ => unreachable!("a validated slice has a list or byte source"),
            })
        } else {
            Slot::BorrowedPlace {
                owner,
                path: fields,
            }
        };
        self.regs[base + dst as usize] = loan;
        Ok(())
    }

    pub(super) fn read_absolute(&self, slot: usize) -> Value {
        self.available_absolute(slot)
            .expect("the checker guarantees definite assignment")
    }

    pub(super) fn available_absolute(&self, slot: usize) -> Option<Value> {
        Some(match self.resolved_slot(slot) {
            Slot::BorrowedPlace { owner, path } => {
                return self.available_borrowed_place(*owner, path);
            }
            Slot::Uninit => return None,
            Slot::Int(value) => Value::Int(*value),
            Slot::Float(value) => Value::Float(*value),
            Slot::Bool(value) => Value::Bool(*value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) | Slot::BorrowedWindow(value) => value.clone(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Borrowed(_) => unreachable!("resolved slots are not borrowed"),
        })
    }

    pub(super) fn read_checked(&self, base: usize, reg: Reg, site: Site) -> Trap<Value> {
        self.available_absolute(base + reg as usize).ok_or_else(|| {
            self.raise_boxed(
                site.module,
                site.span,
                "invalid WIR value: missing operand".into(),
            )
        })
    }

    pub(super) fn read_checked_int(&self, base: usize, reg: Reg, site: Site) -> Trap<i64> {
        let Value::Int(value) = self.read_checked(base, reg, site)? else {
            return Err(self.raise_boxed(
                site.module,
                site.span,
                "invalid WIR value: expected Int".into(),
            ));
        };
        Ok(value)
    }

    pub(super) fn read_int(&self, base: usize, reg: Reg) -> i64 {
        self.read_absolute_int(base + reg as usize)
    }

    pub(super) fn read_absolute_int(&self, slot: usize) -> i64 {
        match self.resolved_slot(slot) {
            Slot::Int(value) | Slot::Direct(Value::Int(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Int(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Int(value) => *value,
                _ => unreachable!("an Int register survived checking with another value"),
            },
            _ => unreachable!("an Int register survived checking with another slot kind"),
        }
    }

    pub(super) fn read_float(&self, base: usize, reg: Reg) -> f64 {
        self.read_absolute_float(base + reg as usize)
    }

    pub(super) fn read_absolute_float(&self, slot: usize) -> f64 {
        match self.resolved_slot(slot) {
            Slot::Float(value) | Slot::Direct(Value::Float(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Float(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Float(value) => *value,
                _ => unreachable!("a Float register survived checking with another value"),
            },
            _ => unreachable!("a Float register survived checking with another slot kind"),
        }
    }

    pub(super) fn read_bool(&self, base: usize, reg: Reg) -> bool {
        self.read_absolute_bool(base + reg as usize)
    }

    pub(super) fn read_absolute_bool(&self, slot: usize) -> bool {
        match self.resolved_slot(slot) {
            Slot::Bool(value) | Slot::Direct(Value::Bool(value)) => *value,
            Slot::BorrowedPlace { owner, path } => match self.read_borrowed_place(*owner, path) {
                Value::Bool(value) => value,
                _ => unreachable!("a verified scalar field borrow has its declared representation"),
            },
            Slot::Cell(cell) => match &*cell.borrow() {
                Value::Bool(value) => *value,
                _ => unreachable!("a Bool register survived checking with another value"),
            },
            _ => unreachable!("a Bool register survived checking with another slot kind"),
        }
    }

    pub(super) fn resolved_slot(&self, slot: usize) -> &Slot {
        &self.regs[self.resolved_slot_index(slot)]
    }

    fn resolved_slot_index(&self, mut slot: usize) -> usize {
        while let Slot::Borrowed(owner) = &self.regs[slot] {
            slot = *owner;
        }
        slot
    }

    pub(super) fn scalar_equal(&self, base: usize, left: Reg, right: Reg) -> Option<bool> {
        match (
            self.resolved_slot(base + left as usize),
            self.resolved_slot(base + right as usize),
        ) {
            (Slot::Int(left), Slot::Int(right)) => Some(left == right),
            #[expect(clippy::float_cmp, reason = "guest Float equality is IEEE equality")]
            (Slot::Float(left), Slot::Float(right)) => Some(left == right),
            (Slot::Bool(left), Slot::Bool(right)) => Some(left == right),
            (Slot::Unit, Slot::Unit) => Some(true),
            _ => None,
        }
    }

    #[cfg_attr(
        target_family = "wasm",
        expect(clippy::unused_self, reason = "only a native slot carries a variant")
    )]
    pub(super) fn native_variant_difference(
        &self,
        base: usize,
        left: Reg,
        right: Reg,
    ) -> Option<bool> {
        #[cfg(not(target_family = "wasm"))]
        fn tag(slot: &Slot) -> Option<(wizir::ids::EnumId, u32)> {
            match slot {
                Slot::Direct(value) => value.variant_of(),
                _ => None,
            }
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let left = tag(self.resolved_slot(base + left as usize))?;
            let right = tag(self.resolved_slot(base + right as usize))?;
            (left != right).then_some(false)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (base, left, right);
            None
        }
    }

    pub(super) fn scalar_ordering(
        &self,
        base: usize,
        left: Reg,
        right: Reg,
    ) -> Option<std::cmp::Ordering> {
        match (
            self.resolved_slot(base + left as usize),
            self.resolved_slot(base + right as usize),
        ) {
            (Slot::Int(left), Slot::Int(right)) => Some(left.cmp(right)),
            (Slot::Float(left), Slot::Float(right)) => left.partial_cmp(right),
            (Slot::Bool(left), Slot::Bool(right)) => Some(left.cmp(right)),
            (Slot::Unit, Slot::Unit) => Some(std::cmp::Ordering::Equal),
            _ => None,
        }
    }

    pub(super) fn set_reg(&mut self, base: usize, reg: Reg, value: Value) {
        let entry = &mut self.regs[base + reg as usize];
        match entry {
            Slot::Cell(cell) => *cell.borrow_mut() = value,
            _ => *entry = Slot::from_value(value),
        }
    }

    pub(super) fn set_slot(&mut self, base: usize, reg: Reg, slot: Slot) {
        let at = base + reg as usize;
        if matches!(self.regs[at], Slot::Cell(_)) {
            let value = self.materialize(slot);
            let Slot::Cell(cell) = &self.regs[at] else {
                unreachable!("the slot just matched as a cell")
            };
            *cell.borrow_mut() = value;
        } else {
            self.regs[at] = slot;
        }
    }

    pub(super) fn set_int(&mut self, base: usize, reg: Reg, value: i64) {
        self.set_slot(base, reg, Slot::Int(value));
    }

    pub(super) fn set_float(&mut self, base: usize, reg: Reg, value: f64) {
        self.set_slot(base, reg, Slot::Float(value));
    }

    pub(super) fn set_bool(&mut self, base: usize, reg: Reg, value: bool) {
        self.set_slot(base, reg, Slot::Bool(value));
    }

    pub(super) fn materialize(&self, slot: Slot) -> Value {
        match slot {
            Slot::Int(value) => Value::Int(value),
            Slot::Float(value) => Value::Float(value),
            Slot::Bool(value) => Value::Bool(value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) | Slot::BorrowedWindow(value) => value,
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Borrowed(owner) => self.read_absolute(owner),
            Slot::BorrowedPlace { owner, path } => self.read_borrowed_place(owner, &path),
            Slot::Uninit => unreachable!("an initialized slot is materialized"),
        }
    }

    pub(super) fn slot_value(&self, slot: &Slot) -> Value {
        match slot {
            Slot::Int(value) => Value::Int(*value),
            Slot::Float(value) => Value::Float(*value),
            Slot::Bool(value) => Value::Bool(*value),
            Slot::Unit => Value::Unit,
            Slot::Direct(value) | Slot::BorrowedWindow(value) => value.clone(),
            Slot::Cell(cell) => cell.borrow().clone(),
            Slot::Borrowed(owner) => self.read_absolute(*owner),
            Slot::BorrowedPlace { owner, path } => self.read_borrowed_place(*owner, path),
            Slot::Uninit => unreachable!("an initialized slot is read"),
        }
    }

    pub(super) fn move_reg(&mut self, base: usize, reg: Reg) -> Slot {
        let at = base + reg as usize;
        match std::mem::replace(&mut self.regs[at], Slot::Uninit) {
            Slot::Cell(cell) => {
                let value = std::mem::replace(&mut *cell.borrow_mut(), Value::unit());
                self.regs[at] = Slot::Cell(cell);
                Slot::from_value(value)
            }
            slot => slot,
        }
    }

    /// A value moved out of a register the compiler knows is dead, leaving a hole.
    pub(super) fn take_reg(&mut self, base: usize, reg: Reg) -> Value {
        let slot = self.move_reg(base, reg);
        self.materialize(slot)
    }

    /// When a shadowed register is released at its last use, a value that reaches a channel stays
    /// in the register's shadow until the block ends ([ADR-0209]). A guard's view of a scrutinee
    /// it has not taken owns nothing.
    pub(super) fn keep_shadow(&mut self, index: usize, base: usize, reg: Reg) {
        let Some(shadow) = self.program.body(self.frames[index].body).shadow_of(reg) else {
            return;
        };
        if !wizexec::interp::value::channels_live() {
            return;
        }
        let at = base + reg as usize;
        let reaches = match &self.regs[at] {
            Slot::Direct(value) => value.reaches_channel(),
            Slot::Cell(cell) => cell.borrow().reaches_channel(),
            _ => false,
        };
        if reaches {
            self.shadows_kept = true;
            self.regs[base + shadow as usize] = self.clone_absolute_slot(at);
        }
    }

    /// Whether every shadow a shadow-only plan names is empty, so it has nothing to release.
    pub(super) fn only_empty_shadows(&self, base: usize, plan: u32) -> bool {
        self.program.cleanups[plan as usize]
            .entries
            .iter()
            .all(|drop| {
                matches!(
                    self.regs[base + drop.slot as usize],
                    Slot::Unit | Slot::Uninit
                )
            })
    }

    /// A store into a shadowed binding releases the copy the shadow kept of its old value.
    pub(super) fn forget_shadow(&mut self, index: usize, base: usize, root: Root) {
        let Root::Local(reg) = root else {
            return;
        };
        if let Some(shadow) = self.program.body(self.frames[index].body).shadow_of(reg) {
            self.regs[base + shadow as usize] = Slot::Uninit;
        }
    }

    /// A cleanup owner taken out of its place, emptying a captured cell: a copy left beside the
    /// value would hand `close` a second reference the interpreter never makes.
    pub(super) fn take_cleanup_reg(&mut self, base: usize, reg: Reg) -> Value {
        let at = base + reg as usize;
        match std::mem::replace(&mut self.regs[at], Slot::Uninit) {
            Slot::Uninit => Value::unit(),
            Slot::Cell(cell) => {
                let value = std::mem::replace(&mut *cell.borrow_mut(), Value::unit());
                self.regs[at] = Slot::Cell(cell);
                value
            }
            Slot::Borrowed(_) | Slot::BorrowedWindow(_) | Slot::BorrowedPlace { .. } => {
                unreachable!("cleanup owners are not borrowed")
            }
            slot => self.materialize(slot),
        }
    }

    pub(super) fn take_root(&mut self, frame: usize, root: Root) -> Value {
        let slot = self.take_root_slot(frame, root);
        self.materialize(slot)
    }

    pub(super) fn take_root_slot(&mut self, frame: usize, root: Root) -> Slot {
        let owner = &mut self.frames[frame];
        match root {
            Root::Local(slot) => {
                let base = owner.base;
                self.move_reg(base, slot)
            }
            Root::Capture(index) => Slot::from_value(owner.captures[index as usize].take()),
        }
    }

    pub(super) fn read_root(&self, frame: usize, root: Root) -> Value {
        self.materialize(self.read_root_slot(frame, root))
    }

    pub(super) fn read_root_slot(&self, frame: usize, root: Root) -> Slot {
        let owner = &self.frames[frame];
        match root {
            Root::Local(slot) => self.clone_absolute_slot(owner.base + slot as usize),
            Root::Capture(index) => Slot::from_value(owner.captures[index as usize].read()),
        }
    }

    pub(super) fn write_root(&mut self, root: Root, value: Value) {
        self.write_root_slot(root, Slot::from_value(value));
    }

    pub(super) fn write_root_slot(&mut self, root: Root, slot: Slot) {
        let index = self.frames.len() - 1;
        let base = self.frames[index].base;
        match root {
            Root::Local(root) => self.write_slot(base, root, slot),
            Root::Capture(capture) => match &self.frames[index].captures[capture as usize] {
                Capture::Cell(cell) => *cell.borrow_mut() = self.materialize(slot),
                Capture::Snapshot(_) => unreachable!("the checker rejects snapshot mutation"),
            },
        }
    }

    pub(super) fn pop_frame(&mut self) -> Frame {
        let mut frame = self.frames.pop().expect("a frame");
        if frame.cache_const.is_some() {
            self.const_frames -= 1;
        }
        if let Some(slots) = frame.persistent_slots {
            debug_assert_eq!(frame.base, 0);
            debug_assert_eq!(frame.caller_base, usize::MAX);
            let slots = self
                .regs
                .get(..slots)
                .expect("a resumed main has one register per logical local")
                .iter()
                .map(|slot| (!matches!(slot, Slot::Uninit)).then(|| self.slot_value(slot)))
                .collect();
            self.saved_main = Some(MainState {
                slots,
                memory: Some(self.memory.clone()),
            });
        }
        self.regs.truncate(frame.base);
        frame.heap.finish();
        frame.cells = Nodes::default();
        frame.memory = None;
        if let Some(caller) = self.frames.last() {
            caller.heap.activate();
        } else {
            heap::deactivate_frame();
        }
        if frame.named {
            Rc::make_mut(&mut self.stack).pop();
        }
        frame
    }

    fn write_slot_value(&mut self, base: usize, reg: Reg, value: Value) {
        self.write_slot(base, reg, Slot::from_value(value));
    }
}
