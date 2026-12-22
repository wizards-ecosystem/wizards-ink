use std::collections::{BTreeMap, VecDeque};

use crate::code::{Access, Frame, Mode, Operand, Place, Type, Writeback, local_operand, operand};

use super::borrows::{Provenance, Summary};
use super::places::{Places, Slots};
use super::{
    Body, Callee, CaptureSrc, CodeLocation, InvalidBytecode, Op, PlanKind, Program, Proj, Reg,
    Root, block_starts, inout_parameters, successors,
};

struct Context<'program> {
    program: &'program Program,
    body: &'program Body,
    summaries: &'program [Summary],
}

#[derive(Clone)]
struct State {
    initialized: Vec<u64>,
    cells: Vec<u64>,
    may_cells: Vec<u64>,
    borrowed: Vec<u64>,
    provenance: BTreeMap<Reg, Provenance>,
    places: Places,
}

impl State {
    fn entry(body: &Body) -> Self {
        let words = (body.registers as usize).div_ceil(64);
        let mut state = Self {
            initialized: vec![0; words],
            cells: vec![0; words],
            may_cells: vec![0; words],
            borrowed: vec![0; words],
            provenance: BTreeMap::new(),
            places: Places::default(),
        };
        for reg in 0..body.param_count().max(body.persistent) {
            Self::insert(&mut state.initialized, reg);
            if reg < body.param_count() && !body.cells.contains(&reg) {
                state.provenance.insert(reg, Provenance::parameter(reg));
            }
        }
        for &reg in &body.cells {
            if reg < body.param_count() {
                Self::insert(&mut state.cells, reg);
                Self::insert(&mut state.may_cells, reg);
            }
        }
        for shadow in body.shadow_start..body.shadow_end {
            Self::insert(&mut state.initialized, shadow);
        }
        state
    }

    fn session_entry(body: &Body, occupied: &[bool]) -> Self {
        let mut state = Self::entry(body);
        for reg in 0..body.persistent {
            if occupied.get(reg as usize) == Some(&true) {
                if body.cells.contains(&reg) {
                    Self::insert(&mut state.cells, reg);
                    Self::insert(&mut state.may_cells, reg);
                }
            } else {
                Self::remove(&mut state.initialized, reg);
            }
        }
        state
    }

    fn places(
        &mut self,
        apply: impl FnOnce(&mut Places, &Slots<'_>) -> Result<(), InvalidBytecode>,
    ) -> Result<(), InvalidBytecode> {
        let Self {
            cells,
            may_cells,
            borrowed,
            places,
            ..
        } = self;
        apply(
            places,
            &Slots {
                cell: &|reg| Self::contains(cells, reg),
                may_cell: &|reg| Self::contains(may_cells, reg),
                borrowed: &|reg| Self::contains(borrowed, reg),
            },
        )
    }

    fn insert(bits: &mut [u64], reg: Reg) {
        bits[reg as usize / 64] |= 1 << (reg % 64);
    }

    fn contains(bits: &[u64], reg: Reg) -> bool {
        bits[reg as usize / 64] & (1 << (reg % 64)) != 0
    }

    fn remove(bits: &mut [u64], reg: Reg) {
        bits[reg as usize / 64] &= !(1 << (reg % 64));
    }

    fn read(&self, reg: Reg, site: CodeLocation) -> Result<(), InvalidBytecode> {
        site.require(
            Self::contains(&self.initialized, reg),
            "a register read is definitely initialized",
        )?;
        self.slot(reg).read(site)
    }

    fn read_owned(
        &self,
        reg: Reg,
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<(), InvalidBytecode> {
        self.read(reg, site)?;
        self.slot(reg).owned(summary, site)
    }

    fn slot(&self, reg: Reg) -> &Provenance {
        self.provenance.get(&reg).unwrap_or(&super::borrows::OWNED)
    }

    /// A register copied into `dst` names an owner other than `dst`, which the copy overwrites.
    fn copy_into(&self, dst: Reg, src: Reg, site: CodeLocation) -> Result<(), InvalidBytecode> {
        site.require(
            !self.slot(src).borrows_from(dst),
            "a register copy's source does not borrow from its destination",
        )
    }

    fn write(&mut self, reg: Reg) {
        self.write_slot(reg, false);
    }

    fn write_slot(&mut self, reg: Reg, borrowed: bool) {
        self.invalidate(reg);
        self.provenance.remove(&reg);
        Self::insert(&mut self.initialized, reg);
        Self::remove(&mut self.borrowed, reg);
        if borrowed && !Self::contains(&self.may_cells, reg) {
            Self::insert(&mut self.borrowed, reg);
        }
    }

    fn release(&mut self, reg: Reg) {
        if !Self::contains(&self.cells, reg) {
            self.invalidate(reg);
            self.provenance.remove(&reg);
            Self::remove(&mut self.initialized, reg);
            Self::remove(&mut self.borrowed, reg);
        }
    }

    fn take(&mut self, reg: Reg, site: CodeLocation) -> Result<(), InvalidBytecode> {
        self.transfer(reg, site)?.read(site)
    }

    fn invalidate(&mut self, reg: Reg) {
        for provenance in self.provenance.values_mut() {
            provenance.invalidate(reg);
        }
    }

    fn invalidate_cells(&mut self) {
        for word in 0..self.may_cells.len() {
            let mut bits = self.may_cells[word];
            while bits != 0 {
                self.invalidate(word as Reg * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
    }

    fn transfer(&mut self, reg: Reg, site: CodeLocation) -> Result<Provenance, InvalidBytecode> {
        self.read(reg, site)?;
        let mut provenance = self.slot(reg).clone();
        if !Self::contains(&self.cells, reg) {
            provenance.invalidate(reg);
        }
        self.release(reg);
        Ok(provenance)
    }

    fn assign(
        &mut self,
        dst: Reg,
        borrowed: bool,
        mut provenance: Provenance,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        if Self::contains(&self.may_cells, dst) {
            provenance.read(site)?;
        }
        if Self::contains(&self.cells, dst) {
            provenance = Provenance::default();
        } else {
            provenance.invalidate(dst);
        }
        self.write_slot(dst, borrowed);
        if provenance.tracked() {
            self.provenance.insert(dst, provenance);
        }
        Ok(())
    }

    fn root(&self, root: Root, site: CodeLocation) -> Result<(), InvalidBytecode> {
        match root {
            Root::Local(reg) => self.read(reg, site),
            Root::Capture(_) => Ok(()),
        }
    }

    fn store(&mut self, root: Root, body: &Body) {
        if let Root::Local(reg) = root {
            self.mark_cell(body, reg);
            self.write(reg);
        } else {
            self.invalidate_cells();
        }
    }

    fn mark_cell(&mut self, body: &Body, reg: Reg) {
        if body.cells.contains(&reg) {
            Self::insert(&mut self.cells, reg);
            Self::insert(&mut self.may_cells, reg);
        }
    }

    fn path(
        &self,
        program: &Program,
        path: u32,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        for &proj in &program.paths[path as usize] {
            match proj {
                Proj::Field(_) | Proj::Payload(..) => {}
                Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => self.read(reg, site)?,
            }
        }
        Ok(())
    }

    fn place(
        &mut self,
        context: &Context<'_>,
        place: Place,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let Context { program, body, .. } = *context;
        let Place { root, path } = place;
        self.root(root, site)?;
        match root {
            Root::Local(reg) if !Self::contains(&self.cells, reg) => {
                let part = &program.paths[path as usize];
                for provenance in self.provenance.values_mut() {
                    provenance.invalidate_part(reg, part, &program.paths);
                }
                self.provenance.remove(&reg);
                Self::remove(&mut self.initialized, reg);
                self.path(program, path, site)?;
                Self::insert(&mut self.initialized, reg);
                self.mark_cell(body, reg);
                Self::remove(&mut self.borrowed, reg);
            }
            Root::Local(reg) => {
                self.take(reg, site)?;
                self.path(program, path, site)?;
                self.store(root, body);
            }
            Root::Capture(_) => {
                self.invalidate_cells();
                self.path(program, path, site)?;
                self.store(root, body);
            }
        }
        Ok(())
    }

    fn meet(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (ours, theirs) in self
            .initialized
            .iter_mut()
            .zip(&other.initialized)
            .chain(self.cells.iter_mut().zip(&other.cells))
        {
            let common = *ours & *theirs;
            changed |= common != *ours;
            *ours = common;
        }
        for (ours, theirs) in self.may_cells.iter_mut().zip(&other.may_cells) {
            let possible = *ours | *theirs;
            changed |= possible != *ours;
            *ours = possible;
        }
        for (&reg, theirs) in &other.provenance {
            changed |= self.provenance.entry(reg).or_default().meet(theirs);
        }
        changed |= self.places.meet(&other.places);
        changed
    }

    /// A type join may leave a definitely initialized drop-only register unreadable. The frame
    /// still determines which registers are lent.
    fn arrive(&mut self, body: &Body, frame: &Frame) {
        self.borrowed.fill(0);
        for shadow in body.shadow_start..body.shadow_end {
            Self::insert(&mut self.initialized, shadow);
        }
        for &(reg, ty) in frame.registers.iter().flatten() {
            if matches!(ty, Type::Lent(_)) && !Self::contains(&self.may_cells, reg) {
                Self::insert(&mut self.borrowed, reg);
            }
        }
    }

    fn step(
        &mut self,
        context: &Context<'_>,
        op: Op,
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<(), InvalidBytecode> {
        let Context { program, body, .. } = *context;
        let place_verdict = self.places(|places, slots| places.step(program, op, site, slots));
        match op {
            Op::Assign(dst, local_operand!(src, Mode::Copy)) => {
                self.read(src, site)?;
                self.copy_into(dst, src, site)?;
                self.write(dst);
            }
            Op::Assign(dst, local_operand!(src, Mode::Move)) => {
                self.copy_into(dst, src, site)?;
                let borrowed = Self::contains(&self.borrowed, src);
                let provenance = self.transfer(src, site)?;
                self.assign(dst, borrowed, provenance, site)?;
            }
            Op::Decompose(dst, operand!(root, 0, Mode::Move), _) => {
                match root {
                    Root::Local(src) => self.take(src, site)?,
                    Root::Capture(_) => self.invalidate_cells(),
                }
                self.write(dst);
            }
            Op::Load(dst, operand!(root, 0, mode)) => self.load_whole(dst, root, mode, site)?,
            Op::Load(dst, Operand { place, mode }) => {
                self.load_part(context, dst, place, mode, site)?;
            }
            Op::Store(
                Place { root, path: 0 },
                local_operand!(src, mode @ (Mode::Copy | Mode::Move)),
            ) => self.store_local(body, root, src, mode, site)?,
            Op::Return(reg) => {
                self.read(reg, site)?;
                self.slot(reg).returned(summary, site)?;
            }
            Op::IterElem(dst, local_operand!(src, Mode::Move), index) => {
                self.read(index, site)?;
                self.read_owned(src, site, summary)?;
                self.invalidate(src);
                self.write(dst);
            }
            Op::Cleanup(scratch, plan) => {
                self.cleanup(program, body, scratch, plan, site, summary)?;
            }
            Op::Closure(dst, _, captures) => {
                for &capture in &program.captures[captures as usize] {
                    self.capture(capture, site, summary)?;
                }
                self.write(dst);
            }
            Op::ReadPath(dst, local_operand!(src, path, mode @ (Mode::Copy | Mode::Move))) => {
                self.read_path(context, dst, src, path, mode, site)?;
            }
            Op::WritePath(place, local_operand!(src, mode @ (Mode::Copy | Mode::Move))) => {
                self.read(src, site)?;
                if mode == Mode::Move {
                    self.take(src, site)?;
                }
                self.place(context, place, site)?;
            }
            Op::TupleWrite(root, path, src, _, _) => {
                self.read(src, site)?;
                self.write(src);
                if program.paths[path as usize].is_empty() {
                    self.store(root, body);
                } else {
                    self.place(context, Place { root, path }, site)?;
                }
            }
            Op::CheckPlace(root, path) => {
                if !program.paths[path as usize].is_empty() {
                    self.root(root, site)?;
                    self.path(program, path, site)?;
                }
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                let writebacks = &program.writebacks[writebacks as usize];
                let returned =
                    self.call(context, callee, (start, count), writebacks, site, summary)?;
                self.assign(dst, false, returned, site)?;
            }
            _ => {
                for (reg, access) in op.effects(program.tables()).accesses {
                    match access {
                        Access::Read(_) | Access::Inspect => self.read(reg, site)?,
                        Access::Take(_) => self.take(reg, site)?,
                        Access::Update(_) => {
                            self.read(reg, site)?;
                            self.write(reg);
                        }
                        Access::Write => self.write(reg),
                        Access::Drop | Access::Clobber => self.release(reg),
                    }
                }
                if other_code_runs(op, site) {
                    self.invalidate_cells();
                }
            }
        }
        place_verdict
    }

    fn call(
        &mut self,
        context: &Context<'_>,
        callee: Callee,
        (start, count): (Reg, u32),
        writebacks: &[Writeback],
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<Provenance, InvalidBytecode> {
        for writeback in writebacks {
            self.place(context, writeback.source.place, site)?;
            self.write(start + writeback.param);
        }
        if matches!(
            callee,
            Callee::Value(_) | Callee::Builtin(_) | Callee::Bound(..)
        ) {
            self.invalidate_cells();
        }
        if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
            self.read(reg, site)?;
        }
        for reg in start + count..start + context.program.call_window(callee, count) {
            self.release(reg);
        }
        let mut returned = self.call_arguments(context, callee, start, count, site, summary)?;
        for writeback in writebacks {
            self.place(context, writeback.source.place, site)?;
            if let Root::Local(reg) = writeback.source.place.root {
                returned.invalidate(reg);
            }
        }
        returned.read(site)?;
        Ok(returned)
    }

    fn load_part(
        &mut self,
        context: &Context<'_>,
        dst: Reg,
        place: Place,
        mode: Mode,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.root(place.root, site)?;
        self.path(context.program, place.path, site)?;
        if mode == Mode::Move {
            self.place(context, place, site)?;
        }
        if mode == Mode::Borrow {
            let Root::Local(src) = place.root else {
                unreachable!("verified field borrow root")
            };
            let provenance = self.slot(src).borrow(src, place.path);
            self.write_slot(dst, true);
            if provenance.tracked() {
                self.provenance.insert(dst, provenance);
            }
        } else {
            self.write(dst);
        }
        Ok(())
    }

    fn load_whole(
        &mut self,
        dst: Reg,
        root: Root,
        mode: Mode,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.root(root, site)?;
        if let (Mode::Copy | Mode::Move, Root::Local(src)) = (mode, root) {
            self.copy_into(dst, src, site)?;
        }
        let borrowed = match (mode, root) {
            (Mode::Borrow, Root::Local(_)) => true,
            (Mode::Move, Root::Local(reg)) => Self::contains(&self.borrowed, reg),
            _ => false,
        };
        let provenance = match (mode, root) {
            (Mode::Borrow, Root::Local(reg)) => self.slot(reg).borrow(reg, 0),
            (Mode::Move, Root::Local(reg)) => self.transfer(reg, site)?,
            (Mode::Move, Root::Capture(_)) => {
                self.invalidate_cells();
                Provenance::default()
            }
            _ => Provenance::default(),
        };
        self.assign(dst, borrowed, provenance, site)
    }

    fn store_local(
        &mut self,
        body: &Body,
        root: Root,
        src: Reg,
        mode: Mode,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.read(src, site)?;
        if let Root::Local(dst) = root {
            self.copy_into(dst, src, site)?;
        }
        let moved = mode == Mode::Move;
        let borrowed = moved && Self::contains(&self.borrowed, src);
        let provenance = if moved {
            self.transfer(src, site)?
        } else {
            Provenance::default()
        };
        match root {
            Root::Local(dst) => {
                self.mark_cell(body, dst);
                self.assign(dst, borrowed, provenance, site)?;
            }
            Root::Capture(_) => {
                provenance.read(site)?;
                self.invalidate_cells();
            }
        }
        Ok(())
    }

    fn cleanup(
        &mut self,
        program: &Program,
        body: &Body,
        scratch: Reg,
        plan: u32,
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<(), InvalidBytecode> {
        let entries = &program.cleanups[plan as usize].entries;
        for drop in entries {
            if body.is_shadow(drop.slot) {
                continue;
            }
            self.read_owned(drop.slot, site, summary)?;
            self.invalidate(drop.slot);
            self.take(drop.slot, site)?;
        }
        if !entries.is_empty() {
            self.invalidate_cells();
            self.invalidate(scratch);
            Self::remove(&mut self.borrowed, scratch);
        }
        Ok(())
    }

    fn capture(
        &mut self,
        capture: CaptureSrc,
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<(), InvalidBytecode> {
        match capture {
            CaptureSrc::Shared(Root::Local(reg)) => self.read_owned(reg, site, summary),
            CaptureSrc::Boxed(Root::Local(reg))
            | CaptureSrc::Snapshot(local_operand!(reg, Mode::Copy)) => self.read(reg, site),
            CaptureSrc::Snapshot(local_operand!(reg, Mode::Move)) => self.take(reg, site),
            CaptureSrc::Shared(Root::Capture(_))
            | CaptureSrc::Boxed(Root::Capture(_))
            | CaptureSrc::Snapshot(operand!(Root::Capture(_), 0, Mode::Copy | Mode::Move)) => {
                Ok(())
            }
            CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
        }
    }

    fn read_path(
        &mut self,
        context: &Context<'_>,
        dst: Reg,
        src: Reg,
        path: u32,
        mode: Mode,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.read(src, site)?;
        if mode == Mode::Move && !Self::contains(&self.borrowed, src) {
            if context.program.paths[path as usize].is_empty() {
                self.take(src, site)?;
            } else {
                let root = Root::Local(src);
                self.place(context, Place { root, path }, site)?;
            }
        }
        self.path(context.program, path, site)?;
        self.write(dst);
        Ok(())
    }

    fn call_arguments(
        &mut self,
        context: &Context<'_>,
        callee: Callee,
        start: Reg,
        count: u32,
        site: CodeLocation,
        summary: &mut Summary,
    ) -> Result<Provenance, InvalidBytecode> {
        let Context {
            program,
            body,
            summaries,
        } = *context;
        let mut returned = Provenance::default();
        let Some(function) = program.function(callee) else {
            for reg in start..start + count {
                self.take(reg, site)?;
            }
            return Ok(returned);
        };
        let target = program.fns[function.0 as usize].0 as usize;
        let mut arguments = Vec::with_capacity(count as usize);
        for reg in start..start + count {
            arguments.push(self.transfer(reg, site)?);
        }
        for (param, argument) in arguments.iter_mut().enumerate() {
            for reg in start..start + count {
                if !Self::contains(&self.cells, reg) {
                    argument.invalidate(reg);
                }
            }
            argument.read(site)?;
            if program.bodies[target].cells.contains(&(param as Reg)) {
                *argument = Provenance::default();
            }
            for &reg in &body.cells {
                if Self::contains(&self.may_cells, reg) {
                    argument.invalidate(reg);
                }
            }
            argument.read(site)?;
            if summaries[target].owned.contains(&(param as Reg)) {
                argument.owned(summary, site)?;
            }
            if summaries[target].returned.contains(&(param as Reg)) {
                returned.meet(argument);
            }
        }
        self.invalidate_cells();
        Ok(returned)
    }
}

/// Code that may write a shared cell can run during these: a body, a task, a loop's next round.
fn other_code_runs(op: Op, site: CodeLocation) -> bool {
    match op {
        Op::ConstRef(..)
        | Op::CallDefault(..)
        | Op::Spawn(..)
        | Op::Supervise(..)
        | Op::IncrementInt(..)
        | Op::ScopeExit
        | Op::MapLit(.., true) => true,
        Op::Jump(target) | Op::BackEdge(target) => Some(target) <= site.pc,
        _ => false,
    }
}

pub(super) fn verify(program: &Program) -> Result<(), InvalidBytecode> {
    summaries(program).map(|_| ())
}

fn summaries(program: &Program) -> Result<Vec<Summary>, InvalidBytecode> {
    let returned: Vec<Vec<Reg>> = program
        .bodies
        .iter()
        .map(|body| inout_parameters(&body.params))
        .collect();
    let mut callers = vec![Vec::new(); program.bodies.len()];
    for (index, body) in program.bodies.iter().enumerate() {
        for op in &body.code {
            if let Op::Call(_, callee, ..) = *op
                && let Some(target) = program.callee_body(callee)
            {
                callers[target.0 as usize].push(index);
            }
        }
    }
    let mut summaries = vec![Summary::default(); program.bodies.len()];
    let mut pending: VecDeque<usize> = (0..program.bodies.len()).collect();
    let mut queued = vec![true; program.bodies.len()];
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let context = Context {
            program,
            body: &program.bodies[index],
            summaries: &summaries,
        };
        let summary = verify_body(
            &context,
            &returned[index],
            CodeLocation::in_body(index),
            None,
        )?;
        if summaries[index] != summary {
            summaries[index] = summary;
            for &caller in &callers[index] {
                if !queued[caller] {
                    queued[caller] = true;
                    pending.push_back(caller);
                }
            }
        }
    }
    Ok(summaries)
}

pub(super) fn verify_session_suffix(
    program: &Program,
    body_id: super::BodyId,
    from: usize,
    occupied: &[bool],
) -> Result<(), InvalidBytecode> {
    let index = body_id.0 as usize;
    let body = &program.bodies[index];
    let site = CodeLocation::in_body(index);
    site.require(
        from < body.code.len(),
        "a session suffix starts within main",
    )?;
    site.require(
        occupied.len() <= body.persistent as usize,
        "a session has no more values than persistent slots",
    )?;
    let summaries = summaries(program)?;
    let context = Context {
        program,
        body,
        summaries: &summaries,
    };
    verify_body(&context, &[], site, Some((from, occupied)))?;
    Ok(())
}

fn verify_body(
    context: &Context<'_>,
    returned: &[Reg],
    site: CodeLocation,
    resume: Option<(usize, &[bool])>,
) -> Result<Summary, InvalidBytecode> {
    let Context { program, body, .. } = *context;
    let mut summary = Summary::default();
    if body.code.is_empty() {
        summary.owned.extend(returned);
        return Ok(summary);
    }
    let mut starts = block_starts(body);
    if let Some((from, _)) = resume {
        starts.push(from);
        starts.sort_unstable();
        starts.dedup();
    }
    let blocks = starts.len() - 1;
    let mut incoming = vec![None; blocks];
    let first = resume.map_or(0, |(from, _)| {
        starts
            .binary_search(&from)
            .expect("a session block starts at its suffix")
    });
    incoming[first] = Some(resume.map_or_else(
        || State::entry(body),
        |(_, occupied)| State::session_entry(body, occupied),
    ));
    let mut queued = vec![false; blocks];
    queued[first] = true;
    let mut framed = vec![None; body.code.len()];
    for frame in &body.frames {
        framed[frame.pc as usize] = Some(frame);
    }
    let mut pending = VecDeque::from([first]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut state = incoming[block]
            .clone()
            .expect("a queued block is reachable");
        if let Some(frame) = framed[starts[block]] {
            state.arrive(body, frame);
        }
        let end = starts[block + 1];
        for pc in starts[block]..end {
            let site = site.at(pc);
            let plan = &program.cleanups[body.unwind[pc] as usize];
            if let PlanKind::PendingCall { .. } = plan.kind {
                for drop in &plan.entries {
                    state.read_owned(drop.slot, site, &mut summary)?;
                }
            }
            state.step(context, body.code[pc], site, &mut summary)?;
        }
        let exits = successors(body.code[end - 1], end);
        if matches!(body.code[end - 1], Op::Return(_)) || exits.contains(&Some(body.code.len())) {
            let exit = site.at(end - 1);
            for &reg in returned {
                state.read_owned(reg, exit, &mut summary)?;
                state.places.read_local(reg, exit)?;
            }
            state.places(|places, slots| places.shared(slots, exit))?;
        }
        for successor in exits.into_iter().flatten() {
            if successor == body.code.len() {
                continue;
            }
            site.require(
                resume.is_none_or(|(from, _)| successor >= from),
                "a session suffix cannot enter earlier code",
            )?;
            let next = starts.binary_search(&successor).expect("a block boundary");
            let changed = if let Some(previous) = &mut incoming[next] {
                previous.meet(&state)
            } else {
                incoming[next] = Some(state.clone());
                true
            };
            if changed && !queued[next] {
                pending.push_back(next);
                queued[next] = true;
            }
        }
    }
    Ok(summary)
}
