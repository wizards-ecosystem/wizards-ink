use std::collections::{BTreeMap, VecDeque};

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::borrows::{Provenance, Summary};
use super::places::{Places, Slots};
use super::{
    Body, Callee, CaptureSrc, ExecutionError, Op, PlanKind, Program, Proj, Reg, Root, Site,
};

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
        for reg in 0..body.param_count() {
            Self::insert(&mut state.initialized, reg);
            if !body.cells.contains(&reg) {
                state.provenance.insert(reg, Provenance::parameter(reg));
            }
        }
        for &reg in &body.cells {
            if reg < body.param_count() {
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
        )?;
        self.slot(reg).read(site)
    }

    fn slot(&self, reg: Reg) -> &Provenance {
        self.provenance.get(&reg).unwrap_or(&super::borrows::OWNED)
    }

    fn write(&mut self, reg: Reg) {
        self.write_slot(reg, false);
    }

    fn write_slot(&mut self, reg: Reg, borrowed: bool) {
        self.invalidate(reg);
        self.provenance.remove(&reg);
        Self::insert(&mut self.initialized, reg);
        self.borrowed[reg as usize / 64] &= !(1 << (reg % 64));
        if borrowed && !Self::contains(&self.may_cells, reg) {
            Self::insert(&mut self.borrowed, reg);
        }
    }

    fn release(&mut self, reg: Reg) {
        if !Self::contains(&self.cells, reg) {
            self.invalidate(reg);
            self.provenance.remove(&reg);
            self.initialized[reg as usize / 64] &= !(1 << (reg % 64));
            self.borrowed[reg as usize / 64] &= !(1 << (reg % 64));
        }
    }

    fn take(&mut self, reg: Reg, site: Site) -> Result<(), ExecutionError> {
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

    fn transfer(&mut self, reg: Reg, site: Site) -> Result<Provenance, ExecutionError> {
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
        site: Site,
    ) -> Result<(), ExecutionError> {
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
        } else {
            self.invalidate_cells();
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
        match root {
            Root::Local(reg) if !Self::contains(&self.cells, reg) => {
                let part = &program.paths[path as usize];
                for provenance in self.provenance.values_mut() {
                    provenance.invalidate_part(reg, part, &program.paths);
                }
                self.provenance.remove(&reg);
                self.initialized[reg as usize / 64] &= !(1 << (reg % 64));
                self.path(program, path, site)?;
                Self::insert(&mut self.initialized, reg);
                if body.cells.contains(&reg) {
                    Self::insert(&mut self.cells, reg);
                    Self::insert(&mut self.may_cells, reg);
                }
                self.borrowed[reg as usize / 64] &= !(1 << (reg % 64));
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
        for (&reg, theirs) in &other.provenance {
            changed |= self.provenance.entry(reg).or_default().meet(theirs);
        }
        changed |= self.places.meet(&other.places);
        changed
    }

    fn step(
        &mut self,
        program: &Program,
        body: &Body,
        op: Op,
        site: Site,
        summaries: &[Summary],
        summary: &mut Summary,
    ) -> Result<(), ExecutionError> {
        let places = self.places(|places, slots| places.step(program, op, site, slots));
        match op {
            Op::Int(dst, _)
            | Op::Float(dst, _)
            | Op::Number(dst, _)
            | Op::Bool(dst, _)
            | Op::Str(dst, _)
            | Op::Unit(dst)
            | Op::FnRef(dst, _)
            | Op::BuiltinRef(dst, _)
            | Op::StructCtorRef(dst, _)
            | Op::VariantRef(dst, _, _)
            | Op::Set(dst)
            | Op::Deque(dst)
            | Op::None(dst) => self.write(dst),
            Op::ConstRef(dst, _) | Op::CallDefault(dst, _) => {
                self.invalidate_cells();
                self.write(dst);
            }
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            )
            | Op::NegInt(dst, src)
            | Op::NegFloat(dst, src)
            | Op::NumericUnary(dst, src, _)
            | Op::Not(dst, src)
            | Op::AddIntImm(dst, src, _)
            | Op::SubIntImm(dst, src, _)
            | Op::MulIntImm(dst, src, _)
            | Op::DivIntImm(dst, src, _)
            | Op::RemIntImm(dst, src, _)
            | Op::Format(dst, src, _)
            | Op::IsVariant(dst, src, _, _)
            | Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            )
            | Op::IterLen(dst, src) => {
                self.read(src, site)?;
                self.write(dst);
            }
            Op::Assign(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let borrowed = Self::contains(&self.borrowed, src);
                let provenance = self.transfer(src, site)?;
                self.assign(dst, borrowed, provenance, site)?;
            }
            Op::Some(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                self.take(src, site)?;
                self.write(dst);
            }
            Op::Release(reg) => self.release(reg),
            Op::Decompose(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
                _,
            ) => {
                self.root(root, site)?;
                match root {
                    Root::Local(src) => {
                        self.take(src, site)?;
                    }
                    Root::Capture(_) => self.invalidate_cells(),
                }
                self.write(dst);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path },
                    mode,
                },
            ) if path != 0 => {
                self.root(root, site)?;
                self.path(program, path, site)?;
                if mode == OperandMode::Move {
                    self.place(program, body, root, path, site)?;
                }
                if mode == OperandMode::Borrow {
                    let Root::Local(src) = root else {
                        unreachable!("verified field borrow root")
                    };
                    let provenance = self.slot(src).borrow(src, path);
                    self.write_slot(dst, true);
                    if provenance.tracked() {
                        self.provenance.insert(dst, provenance);
                    }
                } else {
                    self.write(dst);
                }
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                },
            ) => {
                self.root(root, site)?;
                let borrowed = match (op, root) {
                    (
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Borrow,
                                ..
                            },
                        ),
                        Root::Local(_),
                    ) => true,
                    (
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            },
                        ),
                        Root::Local(reg),
                    ) => Self::contains(&self.borrowed, reg),
                    _ => false,
                };
                let provenance = match (op, root) {
                    (
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Borrow,
                                ..
                            },
                        ),
                        Root::Local(reg),
                    ) => self.slot(reg).borrow(reg, 0),
                    (
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            },
                        ),
                        Root::Local(reg),
                    ) => self.transfer(reg, site)?,
                    (
                        Op::Load(
                            _,
                            Operand {
                                mode: OperandMode::Move,
                                ..
                            },
                        ),
                        Root::Capture(_),
                    ) => {
                        self.invalidate_cells();
                        Provenance::default()
                    }
                    _ => Provenance::default(),
                };
                self.assign(dst, borrowed, provenance, site)?;
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                self.read(src, site)?;
                let borrowed = matches!(
                    op,
                    Op::Store(
                        _,
                        Operand {
                            mode: OperandMode::Move,
                            ..
                        }
                    )
                ) && Self::contains(&self.borrowed, src);
                let provenance = if matches!(
                    op,
                    Op::Store(
                        _,
                        Operand {
                            mode: OperandMode::Move,
                            ..
                        }
                    )
                ) {
                    self.transfer(src, site)?
                } else {
                    Provenance::default()
                };
                match root {
                    Root::Local(dst) => {
                        if body.cells.contains(&dst) {
                            Self::insert(&mut self.cells, dst);
                            Self::insert(&mut self.may_cells, dst);
                        }
                        self.assign(dst, borrowed, provenance, site)?;
                    }
                    Root::Capture(_) => {
                        provenance.read(site)?;
                        self.invalidate_cells();
                    }
                }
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
            | Op::Numeric(dst, a, b, _)
            | Op::Eq(dst, a, b)
            | Op::Ne(dst, a, b)
            | Op::Lt(dst, a, b)
            | Op::Le(dst, a, b)
            | Op::Gt(dst, a, b)
            | Op::Ge(dst, a, b)
            | Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(a),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
                b,
            ) => {
                self.read(a, site)?;
                self.read(b, site)?;
                self.write(dst);
            }
            Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Panic(reg) => {
                self.read(reg, site)?
            }
            Op::Return(reg) => {
                self.read(reg, site)?;
                self.slot(reg).returned(summary, site)?;
            }
            Op::Spawn(dst, src) => {
                self.read(src, site)?;
                self.invalidate_cells();
                self.write(dst);
            }
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
                at,
            ) => {
                self.read(at, site)?;
                self.read(src, site)?;
                self.slot(src).owned(summary, site)?;
                self.invalidate(src);
                self.write(dst);
            }
            Op::IncrementInt(reg, _) => {
                self.read(reg, site)?;
                self.write(reg);
                self.invalidate_cells();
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
                let entries = &program.cleanups[plan as usize].entries;
                for drop in entries {
                    self.read(drop.slot, site)?;
                    self.slot(drop.slot).owned(summary, site)?;
                    self.invalidate(drop.slot);
                    self.take(drop.slot, site)?;
                }
                if !entries.is_empty() {
                    self.invalidate_cells();
                    self.invalidate(scratch);
                    self.borrowed[scratch as usize / 64] &= !(1 << (scratch % 64));
                }
            }
            Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
                for reg in start..start + count {
                    self.take(reg, site)?;
                }
                self.write(dst);
            }
            Op::MapLit(dst, start, pairs, cleanup_displaced) => {
                for reg in start..start + pairs * 2 {
                    self.take(reg, site)?;
                }
                if cleanup_displaced {
                    self.invalidate_cells();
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
                        CaptureSrc::Shared(Root::Local(reg)) => {
                            self.read(reg, site)?;
                            self.slot(reg).owned(summary, site)?;
                        }
                        CaptureSrc::Boxed(Root::Local(reg))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        }) => self.read(reg, site)?,
                        CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => self.take(reg, site)?,
                        CaptureSrc::Shared(Root::Capture(_))
                        | CaptureSrc::Boxed(Root::Capture(_))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(_),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(_),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => {}
                        CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
                    }
                }
                self.write(dst);
            }
            Op::ReadPath(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy,
                },
            )
            | Op::ReadPath(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                self.read(src, site)?;
                if matches!(
                    op,
                    Op::ReadPath(
                        _,
                        Operand {
                            mode: OperandMode::Move,
                            ..
                        }
                    )
                ) && !Self::contains(&self.borrowed, src)
                {
                    if program.paths[path as usize].is_empty() {
                        self.take(src, site)?;
                    } else {
                        self.place(program, body, Root::Local(src), path, site)?;
                    }
                }
                self.path(program, path, site)?;
                self.write(dst);
            }
            Op::WritePath(
                Place { root, path },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                self.read(src, site)?;
                if matches!(
                    op,
                    Op::WritePath(
                        _,
                        Operand {
                            mode: OperandMode::Move,
                            ..
                        }
                    )
                ) {
                    self.take(src, site)?;
                }
                self.place(program, body, root, path, site)?;
            }
            Op::TupleWrite(root, path, src, _, _) => {
                self.read(src, site)?;
                self.write(src);
                if program.paths[path as usize].is_empty() {
                    self.store(root, body);
                } else {
                    self.place(program, body, root, path, site)?;
                }
            }
            Op::CheckPlace(root, path) => {
                if !program.paths[path as usize].is_empty() {
                    self.root(root, site)?;
                    self.path(program, path, site)?;
                }
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                for writeback in &program.writebacks[writebacks as usize] {
                    self.place(
                        program,
                        body,
                        writeback.source.place.root,
                        writeback.source.place.path,
                        site,
                    )?;
                    self.write(start + writeback.param);
                }
                if matches!(callee, Callee::Value(_) | Callee::Builtin(_)) {
                    self.invalidate_cells();
                }
                if let Callee::Value(reg) = callee {
                    self.read(reg, site)?;
                }
                let mut result = Provenance::default();
                if let Some(function) = program.function(callee) {
                    let general = program.fns[function.0 as usize].0 as usize;
                    let copy = matches!(callee, Callee::Fn(_))
                        && site.pc.is_some_and(|pc| body.enters_copy(pc as usize));
                    let targets = [general, program.call_target(function, copy).0 as usize];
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
                        if targets
                            .iter()
                            .any(|target| program.bodies[*target].cells.contains(&(param as Reg)))
                        {
                            *argument = Provenance::default();
                        }
                        for &reg in &body.cells {
                            if Self::contains(&self.may_cells, reg) {
                                argument.invalidate(reg);
                            }
                        }
                        argument.read(site)?;
                        if targets
                            .iter()
                            .any(|target| summaries[*target].owned.contains(&(param as Reg)))
                        {
                            argument.owned(summary, site)?;
                        }
                        if targets
                            .iter()
                            .any(|target| summaries[*target].returned.contains(&(param as Reg)))
                        {
                            result.meet(argument);
                        }
                    }
                    self.invalidate_cells();
                } else {
                    for reg in start..start + count {
                        self.take(reg, site)?;
                    }
                }
                for writeback in &program.writebacks[writebacks as usize] {
                    self.place(
                        program,
                        body,
                        writeback.source.place.root,
                        writeback.source.place.path,
                        site,
                    )?;
                    if let Root::Local(reg) = writeback.source.place.root {
                        result.invalidate(reg);
                    }
                }
                result.read(site)?;
                self.assign(dst, false, result, site)?;
            }
            Op::ScopeExit => self.invalidate_cells(),
            Op::Jump(target) => {
                if Some(target) <= site.pc {
                    self.invalidate_cells();
                }
            }
            Op::ScopeEnter | Op::Unreachable => {}
            Op::Assign(..)
            | Op::Load(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
        }
        places
    }

    fn places(
        &mut self,
        apply: impl FnOnce(&mut Places, &Slots<'_>) -> Result<(), ExecutionError>,
    ) -> Result<(), ExecutionError> {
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
}

fn successors(op: Op, next: usize) -> [Option<usize>; 2] {
    match op {
        Op::Jump(target) | Op::IncrementInt(_, target) => [Some(target as usize), None],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            [Some(next), Some(target as usize)]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => [None, None],
        _ => [Some(next), None],
    }
}

pub(super) fn verify(program: &Program) -> Result<(), ExecutionError> {
    let returned: Vec<Vec<Reg>> = program
        .bodies
        .iter()
        .map(|body| {
            body.params
                .iter()
                .enumerate()
                .filter_map(|(index, param)| {
                    (param.mode == super::ParamMode::Inout).then_some(index as Reg)
                })
                .collect()
        })
        .collect();
    let mut summaries = vec![Summary::default(); program.bodies.len()];
    loop {
        let mut changed = false;
        for (index, body) in program.bodies.iter().enumerate() {
            let summary = verify_body(
                program,
                body,
                &returned[index],
                &summaries,
                Site {
                    body: Some(index as u32),
                    pc: None,
                },
            )?;
            changed |= summaries[index] != summary;
            summaries[index] = summary;
        }
        if !changed {
            return Ok(());
        }
    }
}

fn verify_body(
    program: &Program,
    body: &Body,
    returned: &[Reg],
    summaries: &[Summary],
    site: Site,
) -> Result<Summary, ExecutionError> {
    let mut summary = Summary::default();
    if body.code.is_empty() {
        summary.owned.extend(returned);
        return Ok(summary);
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
                | Op::Unreachable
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
            let site = Site {
                pc: Some(pc as u32),
                ..site
            };
            let plan = &program.cleanups[body.unwind[pc] as usize];
            if let PlanKind::PendingCall { .. } = plan.kind {
                for drop in &plan.entries {
                    state.read(drop.slot, site)?;
                    state.slot(drop.slot).owned(&mut summary, site)?;
                }
            }
            state.step(program, body, body.code[pc], site, summaries, &mut summary)?;
        }
        let exits = successors(body.code[end - 1], end);
        if matches!(body.code[end - 1], Op::Return(_)) || exits.contains(&Some(body.code.len())) {
            let exit = Site {
                pc: Some((end - 1) as u32),
                ..site
            };
            for &reg in returned {
                state.read(reg, exit)?;
                state.slot(reg).owned(&mut summary, exit)?;
                state.places.read_local(reg, exit)?;
            }
            state.places(|places, slots| places.shared(slots, exit))?;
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
    Ok(summary)
}

#[cfg(test)]
mod tests;
