use std::collections::VecDeque;

use super::{Body, Callee, CaptureSrc, ExecutionError, Op, Program, Proj, Reg, Root, Site};

#[derive(Clone)]
struct State {
    initialized: Vec<u64>,
    cells: Vec<u64>,
    may_cells: Vec<u64>,
    borrowed: Vec<u64>,
}

impl State {
    fn entry(body: &Body) -> Self {
        let words = (body.registers as usize).div_ceil(64);
        let mut state = Self {
            initialized: vec![0; words],
            cells: vec![0; words],
            may_cells: vec![0; words],
            borrowed: vec![0; words],
        };
        for reg in 0..body.params {
            state.write(reg);
        }
        for &reg in &body.cells {
            if reg < body.params {
                Self::insert(&mut state.cells, reg);
                Self::insert(&mut state.may_cells, reg);
            }
        }
        state
    }

    fn contains(bits: &[u64], reg: Reg) -> bool {
        bits[reg as usize / 64] & (1 << (reg % 64)) != 0
    }

    fn insert(bits: &mut [u64], reg: Reg) {
        bits[reg as usize / 64] |= 1 << (reg % 64);
    }

    fn read(&self, reg: Reg, site: Site) -> Result<(), ExecutionError> {
        site.require(
            Self::contains(&self.initialized, reg),
            "a register read is definitely initialized",
        )
    }

    fn write(&mut self, reg: Reg) {
        self.write_slot(reg, false);
    }

    fn write_slot(&mut self, reg: Reg, borrowed: bool) {
        Self::insert(&mut self.initialized, reg);
        self.borrowed[reg as usize / 64] &= !(1 << (reg % 64));
        if borrowed && !Self::contains(&self.may_cells, reg) {
            Self::insert(&mut self.borrowed, reg);
        }
    }

    fn release(&mut self, reg: Reg) {
        if !Self::contains(&self.cells, reg) {
            self.initialized[reg as usize / 64] &= !(1 << (reg % 64));
            self.borrowed[reg as usize / 64] &= !(1 << (reg % 64));
        }
    }

    fn take(&mut self, reg: Reg, site: Site) -> Result<(), ExecutionError> {
        self.read(reg, site)?;
        self.release(reg);
        Ok(())
    }

    fn root(&self, root: Root, site: Site) -> Result<(), ExecutionError> {
        match root {
            Root::Local(reg) => self.read(reg, site),
            Root::Capture(_) => Ok(()),
        }
    }

    fn store(&mut self, root: Root, body: &Body) {
        self.store_slot(root, body, false);
    }

    fn store_slot(&mut self, root: Root, body: &Body, borrowed: bool) {
        if let Root::Local(reg) = root {
            if body.cells.contains(&reg) {
                Self::insert(&mut self.cells, reg);
                Self::insert(&mut self.may_cells, reg);
            }
            self.write_slot(reg, borrowed);
        }
    }

    fn path(&self, program: &Program, path: u32, site: Site) -> Result<(), ExecutionError> {
        for &proj in &program.paths[path as usize] {
            match proj {
                Proj::Field(_) => {}
                Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => self.read(reg, site)?,
            }
        }
        Ok(())
    }

    fn place(
        &mut self,
        program: &Program,
        body: &Body,
        root: Root,
        path: u32,
        site: Site,
    ) -> Result<(), ExecutionError> {
        self.root(root, site)?;
        if let Root::Local(reg) = root {
            self.release(reg);
        }
        self.path(program, path, site)?;
        self.store(root, body);
        Ok(())
    }

    fn meet(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (ours, theirs) in self
            .initialized
            .iter_mut()
            .zip(&other.initialized)
            .chain(self.cells.iter_mut().zip(&other.cells))
            .chain(self.borrowed.iter_mut().zip(&other.borrowed))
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
        changed
    }

    fn step(
        &mut self,
        program: &Program,
        body: &Body,
        op: Op,
        site: Site,
    ) -> Result<(), ExecutionError> {
        match op {
            Op::Int(dst, _)
            | Op::Float(dst, _)
            | Op::Bool(dst, _)
            | Op::Str(dst, _)
            | Op::Unit(dst)
            | Op::FnRef(dst, _)
            | Op::BuiltinRef(dst, _)
            | Op::StructCtorRef(dst, _)
            | Op::VariantRef(dst, _, _)
            | Op::ConstRef(dst, _)
            | Op::Set(dst)
            | Op::Deque(dst)
            | Op::None(dst)
            | Op::CallDefault(dst, _) => self.write(dst),
            Op::Dup(dst, src)
            | Op::NegInt(dst, src)
            | Op::NegFloat(dst, src)
            | Op::Not(dst, src)
            | Op::AddIntImm(dst, src, _)
            | Op::SubIntImm(dst, src, _)
            | Op::MulIntImm(dst, src, _)
            | Op::DivIntImm(dst, src, _)
            | Op::RemIntImm(dst, src, _)
            | Op::Project(dst, src, _)
            | Op::Format(dst, src, _)
            | Op::IsVariant(dst, src, _, _)
            | Op::Some(dst, src)
            | Op::IterLen(dst, src)
            | Op::Spawn(dst, src) => {
                self.read(src, site)?;
                self.write(dst);
            }
            Op::Move(dst, src) => {
                let borrowed = Self::contains(&self.borrowed, src);
                self.take(src, site)?;
                self.write_slot(dst, borrowed);
            }
            Op::TakeProject(dst, src, _) | Op::TakeSome(dst, src) => {
                self.take(src, site)?;
                self.write(dst);
            }
            Op::Release(reg) => self.release(reg),
            Op::Load(dst, root) | Op::Borrow(dst, root) | Op::TakeLoad(dst, root) => {
                self.root(root, site)?;
                let borrowed = match (op, root) {
                    (Op::Borrow(..), Root::Local(_)) => true,
                    (Op::TakeLoad(..), Root::Local(reg)) => Self::contains(&self.borrowed, reg),
                    _ => false,
                };
                if matches!(op, Op::TakeLoad(..))
                    && let Root::Local(reg) = root
                {
                    self.release(reg);
                }
                self.write_slot(dst, borrowed);
            }
            Op::Store(root, src) | Op::TakeStore(root, src) => {
                self.read(src, site)?;
                let borrowed =
                    matches!(op, Op::TakeStore(..)) && Self::contains(&self.borrowed, src);
                if matches!(op, Op::TakeStore(..)) {
                    self.release(src);
                }
                self.store_slot(root, body, borrowed);
            }
            Op::AddInt(dst, a, b)
            | Op::SubInt(dst, a, b)
            | Op::MulInt(dst, a, b)
            | Op::DivInt(dst, a, b)
            | Op::RemInt(dst, a, b)
            | Op::AddFloat(dst, a, b)
            | Op::SubFloat(dst, a, b)
            | Op::MulFloat(dst, a, b)
            | Op::DivFloat(dst, a, b)
            | Op::RemFloat(dst, a, b)
            | Op::Eq(dst, a, b)
            | Op::Ne(dst, a, b)
            | Op::Lt(dst, a, b)
            | Op::Le(dst, a, b)
            | Op::Gt(dst, a, b)
            | Op::Ge(dst, a, b)
            | Op::IterElem(dst, a, b)
            | Op::IterTake(dst, a, b) => {
                self.read(a, site)?;
                self.read(b, site)?;
                self.write(dst);
            }
            Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
                self.read(reg, site)?
            }
            Op::IncrementInt(reg, _) => {
                self.read(reg, site)?;
                self.write(reg);
            }
            Op::JumpIfIntGe(a, b, _) => {
                self.read(a, site)?;
                self.read(b, site)?;
            }
            Op::IterAdvance(dst, src) => {
                self.read(dst, site)?;
                self.read(src, site)?;
                self.write(dst);
            }
            Op::Cleanup(scratch, plan) => {
                for drop in &program.cleanups[plan as usize] {
                    self.take(drop.slot, site)?;
                }
                if !program.cleanups[plan as usize].is_empty() {
                    self.borrowed[scratch as usize / 64] &= !(1 << (scratch % 64));
                }
            }
            Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
                for reg in start..start + count {
                    self.take(reg, site)?;
                }
                self.write(dst);
            }
            Op::MapLit(dst, start, pairs, _) => {
                for reg in start..start + pairs * 2 {
                    self.take(reg, site)?;
                }
                self.write(dst);
            }
            Op::Concat(dst, start, count) => {
                for reg in start..start + count {
                    self.read(reg, site)?;
                }
                self.write(dst);
            }
            Op::Closure(dst, _, captures) => {
                for &capture in &program.captures[captures as usize] {
                    match capture {
                        CaptureSrc::LocalShared(reg)
                        | CaptureSrc::LocalBoxed(reg)
                        | CaptureSrc::LocalCopy(reg) => self.read(reg, site)?,
                        CaptureSrc::LocalMove(reg) => self.take(reg, site)?,
                        CaptureSrc::CaptureShared(_)
                        | CaptureSrc::CaptureBoxed(_)
                        | CaptureSrc::CaptureCopy(_)
                        | CaptureSrc::CaptureMove(_) => {}
                    }
                }
                self.write(dst);
            }
            Op::ReadPath(dst, src, path)
            | Op::ReadPlace(dst, src, path)
            | Op::TakeReadPath(dst, src, path) => {
                self.read(src, site)?;
                if matches!(op, Op::TakeReadPath(..)) && !Self::contains(&self.borrowed, src) {
                    self.release(src);
                }
                self.path(program, path, site)?;
                self.write(dst);
            }
            Op::WritePath(root, path, src) | Op::TakeWritePath(root, path, src) => {
                self.read(src, site)?;
                if matches!(op, Op::TakeWritePath(..)) {
                    self.release(src);
                }
                self.place(program, body, root, path, site)?;
            }
            Op::TupleWrite(root, path, src, _) => {
                self.read(src, site)?;
                self.write(src);
                self.place(program, body, root, path, site)?;
            }
            Op::CheckPlace(root, path) => {
                if !program.paths[path as usize].is_empty() {
                    self.root(root, site)?;
                    self.path(program, path, site)?;
                }
            }
            Op::TakePlace(dst, root, path) => {
                self.place(program, body, root, path, site)?;
                self.write(dst);
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                for writeback in &program.writebacks[writebacks as usize] {
                    self.place(program, body, writeback.root, writeback.path, site)?;
                    self.write(start + writeback.param);
                }
                if let Callee::Value(reg) = callee {
                    self.read(reg, site)?;
                }
                for reg in start..start + count {
                    self.take(reg, site)?;
                }
                for writeback in &program.writebacks[writebacks as usize] {
                    self.place(program, body, writeback.root, writeback.path, site)?;
                }
                self.write(dst);
            }
            Op::Jump(_) | Op::ScopeEnter | Op::ScopeExit => {}
        }
        Ok(())
    }
}

fn successors(op: Op, next: usize) -> [Option<usize>; 2] {
    match op {
        Op::Jump(target) | Op::IncrementInt(_, target) => [Some(target as usize), None],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            [Some(next), Some(target as usize)]
        }
        Op::Return(_) | Op::Panic(_) => [None, None],
        _ => [Some(next), None],
    }
}

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    let mut returned = vec![Vec::new(); program.bodies.len()];
    for body in &program.bodies {
        for &op in &body.code {
            if let Op::Call(_, Callee::Fn(function), _, _, writebacks) = op {
                let target = program.fns[function.0 as usize].0 as usize;
                returned[target].extend(
                    program.writebacks[writebacks as usize]
                        .iter()
                        .map(|writeback| writeback.param),
                );
            }
        }
    }
    for (index, (body, returned)) in program.bodies.iter().zip(&mut returned).enumerate() {
        returned.sort_unstable();
        returned.dedup();
        verify_body(
            program,
            body,
            returned,
            Site {
                body: Some(index as u32),
                pc: None,
            },
        )?;
    }
    Ok(())
}

fn verify_body(
    program: &Program,
    body: &Body,
    returned: &[Reg],
    site: Site,
) -> Result<(), ExecutionError> {
    if body.code.is_empty() {
        return Ok(());
    }
    let mut starts = vec![0, body.code.len()];
    for (pc, &op) in body.code.iter().enumerate() {
        if matches!(
            op,
            Op::Jump(_)
                | Op::IncrementInt(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
                | Op::Return(_)
                | Op::Panic(_)
        ) {
            starts.push(pc + 1);
            starts.extend(successors(op, pc + 1).into_iter().flatten());
        }
    }
    starts.sort_unstable();
    starts.dedup();
    let blocks = starts.len() - 1;
    let mut incoming = vec![None; blocks];
    incoming[0] = Some(State::entry(body));
    let mut queued = vec![false; blocks];
    queued[0] = true;
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut state = incoming[block]
            .clone()
            .expect("a queued block is reachable");
        let end = starts[block + 1];
        for pc in starts[block]..end {
            state.step(
                program,
                body,
                body.code[pc],
                Site {
                    pc: Some(pc as u32),
                    ..site
                },
            )?;
        }
        let exits = successors(body.code[end - 1], end);
        if matches!(body.code[end - 1], Op::Return(_)) || exits.contains(&Some(body.code.len())) {
            for &reg in returned {
                state.read(
                    reg,
                    Site {
                        pc: Some((end - 1) as u32),
                        ..site
                    },
                )?;
            }
        }
        for successor in exits.into_iter().flatten() {
            if successor == body.code.len() {
                continue;
            }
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
    Ok(())
}
