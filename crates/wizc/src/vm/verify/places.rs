use std::collections::{BTreeMap, BTreeSet};

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::{CaptureSrc, ExecutionError, Op, Program, Proj, Reg, Root, Site};

pub(super) const HOLE: &str = "a place read does not reach an unfilled hole";
pub(super) const CURSOR: &str = "a consuming iteration takes only elements past its cursor";
pub(super) const SHARED: &str = "no shared cell or capture holds a hole while other code can run";

/// Truncating a longer hole to this depth only enlarges it, and keeps joins finite.
const DEPTH: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Local(Reg),
    Capture(u32),
}

impl From<Root> for Owner {
    fn from(root: Root) -> Self {
        match root {
            Root::Local(reg) => Self::Local(reg),
            Root::Capture(index) => Self::Capture(index),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Field(u32),
    /// An element named by an index register unchanged since, or by no known register.
    Element(Option<Reg>),
}

/// Elements a consuming iteration may already have taken.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cursor {
    Before(Reg),
    Through(Reg),
    Unknown,
}

impl Cursor {
    #[must_use]
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (left, right) if left == right => left,
            (Self::Before(before), Self::Through(through))
            | (Self::Through(through), Self::Before(before))
                if before == through =>
            {
                Self::Through(through)
            }
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
struct Holes {
    paths: BTreeSet<Vec<Step>>,
    cursor: Option<Cursor>,
}

impl Holes {
    fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.cursor.is_none()
    }
}

enum Relation {
    Disjoint,
    Encloses { exact: bool },
    Same { exact: bool },
    Inside,
}

/// Registers whose slot facts the place transfer consults before an instruction.
pub(super) struct Slots<'cell> {
    pub(super) cell: &'cell dyn Fn(Reg) -> bool,
    pub(super) may_cell: &'cell dyn Fn(Reg) -> bool,
    pub(super) borrowed: &'cell dyn Fn(Reg) -> bool,
}

#[derive(Clone, Default)]
pub(super) struct Places {
    owners: BTreeMap<Owner, Holes>,
}

impl Places {
    pub(super) fn meet(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (owner, theirs) in &other.owners {
            let ours = self.owners.entry(*owner).or_default();
            for path in &theirs.paths {
                changed |= ours.paths.insert(path.clone());
            }
            if let Some(cursor) = theirs.cursor {
                let joined = ours.cursor.map_or(cursor, |ours| ours.join(cursor));
                changed |= ours.cursor != Some(joined);
                ours.cursor = Some(joined);
            }
        }
        changed
    }

    pub(super) fn read_local(&self, reg: Reg, site: Site) -> Result<(), ExecutionError> {
        self.read(Owner::Local(reg), site)
    }

    pub(super) fn shared(&self, slots: &Slots<'_>, site: Site) -> Result<(), ExecutionError> {
        site.require(
            self.owners.keys().all(|owner| match *owner {
                Owner::Local(reg) => !(slots.may_cell)(reg),
                Owner::Capture(_) => false,
            }),
            SHARED,
        )
    }

    pub(super) fn step(
        &mut self,
        program: &Program,
        op: Op,
        site: Site,
        slots: &Slots<'_>,
    ) -> Result<(), ExecutionError> {
        if self.owners.is_empty()
            && !matches!(op, |Op::Load(
                _,
                Operand {
                    mode: OperandMode::Move,
                    ..
                },
            )| Op::TupleWrite(..)
                | Op::IterElem(
                    _,
                    Operand {
                        mode: OperandMode::Move,
                        ..
                    },
                    _
                ))
        {
            return Ok(());
        }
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
            | Op::None(dst) => self.overwrite(dst),
            Op::ConstRef(dst, _) | Op::CallDefault(dst, _) => {
                self.shared(slots, site)?;
                self.overwrite(dst);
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
            ) => {
                let holes = self.get(Owner::Local(src));
                self.define(dst, holes);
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
                let holes = self.get(Owner::Local(src));
                self.consume(src, slots);
                self.define(dst, holes);
            }
            Op::NegInt(dst, src)
            | Op::NegFloat(dst, src)
            | Op::NumericUnary(dst, src, _)
            | Op::Not(dst, src)
            | Op::AddIntImm(dst, src, _)
            | Op::SubIntImm(dst, src, _)
            | Op::MulIntImm(dst, src, _)
            | Op::DivIntImm(dst, src, _)
            | Op::RemIntImm(dst, src, _)
            | Op::Format(dst, src, _)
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
            ) => {
                self.read(Owner::Local(src), site)?;
                self.overwrite(dst);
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
                self.read(Owner::Local(src), site)?;
                self.consume(src, slots);
                self.overwrite(dst);
            }
            Op::IterLen(dst, src) | Op::IsVariant(dst, src, _, _) => {
                self.shallow(Owner::Local(src), site)?;
                self.overwrite(dst);
            }
            Op::Release(reg) => self.consume(reg, slots),
            Op::Decompose(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
                _,
            ) => {
                self.read(root.into(), site)?;
                if let Root::Local(src) = root {
                    self.consume(src, slots);
                } else {
                    self.assign(
                        root.into(),
                        Holes {
                            paths: BTreeSet::from([Vec::new()]),
                            cursor: None,
                        },
                    );
                }
                self.overwrite(dst);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path },
                    mode,
                },
            ) if path != 0 => {
                self.operands(program, path, site)?;
                let path = steps(&program.paths[path as usize]);
                let holes = if mode == OperandMode::Move {
                    let holes = self.take(root.into(), path, site)?;
                    self.root_changed(root);
                    holes
                } else {
                    self.project(root.into(), &path, site)?
                };
                self.define(dst, holes);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Copy | OperandMode::Borrow,
                },
            ) => {
                let holes = self.get(root.into());
                self.define(dst, holes);
            }
            Op::Load(
                dst,
                Operand {
                    place: Place { root, path: 0 },
                    mode: OperandMode::Move,
                },
            ) => {
                let holes = self.get(root.into());
                if let Root::Local(reg) = root {
                    self.consume(reg, slots);
                }
                self.define(dst, holes);
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let holes = self.get(Owner::Local(src));
                self.store(root, holes);
            }
            Op::Store(
                Place { root, path: 0 },
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => {
                let holes = self.get(Owner::Local(src));
                self.consume(src, slots);
                self.store(root, holes);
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
            | Op::Ge(dst, a, b) => {
                self.read(Owner::Local(a), site)?;
                self.read(Owner::Local(b), site)?;
                self.overwrite(dst);
            }
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
                at,
            ) => {
                self.read(Owner::Local(at), site)?;
                let holes = self.project(Owner::Local(src), &[Step::Element(Some(at))], site)?;
                self.define(dst, holes);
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
                self.read(Owner::Local(at), site)?;
                let holes = self.iterate(src, at, site)?;
                self.define(dst, holes);
            }
            Op::Jump(target) => {
                if Some(target) <= site.pc {
                    self.shared(slots, site)?;
                }
            }
            Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) => {
                self.read(Owner::Local(reg), site)?;
            }
            Op::JumpIfIntGe(a, b, _) => {
                self.read(Owner::Local(a), site)?;
                self.read(Owner::Local(b), site)?;
            }
            Op::IncrementInt(reg, _) => {
                self.read(Owner::Local(reg), site)?;
                self.owners.remove(&Owner::Local(reg));
                self.index_changed(reg, |cursor, reg| match cursor {
                    Cursor::Through(at) if at == reg => Cursor::Before(at),
                    other => other,
                });
                self.shared(slots, site)?;
            }
            Op::IterAdvance(dst, src) => {
                self.read(Owner::Local(dst), site)?;
                self.shallow(Owner::Local(src), site)?;
                self.owners.remove(&Owner::Local(dst));
                self.index_changed(dst, |cursor, _| cursor);
            }
            Op::Return(reg) | Op::Panic(reg) => {
                self.read(Owner::Local(reg), site)?;
                self.shared(slots, site)?;
            }
            Op::Spawn(dst, src) => {
                self.read(Owner::Local(src), site)?;
                self.shared(slots, site)?;
                self.overwrite(dst);
            }
            Op::Cleanup(scratch, plan) => {
                let drops = &program.cleanups[plan as usize].entries;
                for drop in drops {
                    self.overwrite(drop.slot);
                }
                if !drops.is_empty() {
                    self.overwrite(scratch);
                    self.shared(slots, site)?;
                }
            }
            Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
                for reg in start..start + count {
                    self.read(Owner::Local(reg), site)?;
                    self.overwrite(reg);
                }
                self.overwrite(dst);
            }
            Op::MapLit(dst, start, pairs, displaced) => {
                for reg in start..start + pairs * 2 {
                    self.read(Owner::Local(reg), site)?;
                    self.overwrite(reg);
                }
                if displaced {
                    self.shared(slots, site)?;
                }
                self.overwrite(dst);
            }
            Op::Concat(dst, start, count) => {
                for reg in start..start + count {
                    self.read(Owner::Local(reg), site)?;
                }
                self.overwrite(dst);
            }
            Op::Closure(dst, _, captures) => {
                for &capture in &program.captures[captures as usize] {
                    match capture {
                        CaptureSrc::Shared(Root::Local(reg))
                        | CaptureSrc::Boxed(Root::Local(reg))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        }) => self.read(Owner::Local(reg), site)?,
                        CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Local(reg),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => {
                            self.read(Owner::Local(reg), site)?;
                            self.consume(reg, slots);
                        }
                        CaptureSrc::Shared(Root::Capture(index))
                        | CaptureSrc::Boxed(Root::Capture(index))
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(index),
                                    path: 0,
                                },
                            mode: OperandMode::Copy,
                        })
                        | CaptureSrc::Snapshot(Operand {
                            place:
                                Place {
                                    root: Root::Capture(index),
                                    path: 0,
                                },
                            mode: OperandMode::Move,
                        }) => {
                            self.read(Owner::Capture(index), site)?;
                        }
                        CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
                    }
                }
                self.overwrite(dst);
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
                self.operands(program, path, site)?;
                let holes = self.project(
                    Owner::Local(src),
                    &steps(&program.paths[path as usize]),
                    site,
                )?;
                if matches!(
                    op,
                    Op::ReadPath(
                        _,
                        Operand {
                            mode: OperandMode::Move,
                            ..
                        }
                    )
                ) && !(slots.borrowed)(src)
                {
                    self.take(
                        Owner::Local(src),
                        steps(&program.paths[path as usize]),
                        site,
                    )?;
                    self.root_changed(Root::Local(src));
                }
                self.define(dst, holes);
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
                self.operands(program, path, site)?;
                let holes = self.get(Owner::Local(src));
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
                    self.consume(src, slots);
                }
                self.write(
                    root.into(),
                    &steps(&program.paths[path as usize]),
                    holes,
                    site,
                )?;
                self.root_changed(root);
            }
            Op::TupleWrite(root, path, src, source_path, _) => {
                self.operands(program, path, site)?;
                let holes = self.take(
                    Owner::Local(src),
                    steps(&program.paths[source_path as usize]),
                    site,
                )?;
                self.changed(src);
                self.write(
                    root.into(),
                    &steps(&program.paths[path as usize]),
                    holes,
                    site,
                )?;
                self.root_changed(root);
            }
            Op::CheckPlace(root, path) => {
                if !program.paths[path as usize].is_empty() {
                    self.operands(program, path, site)?;
                    self.project(root.into(), &steps(&program.paths[path as usize]), site)?;
                }
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                let writebacks = &program.writebacks[writebacks as usize];
                for writeback in writebacks {
                    self.operands(program, writeback.source.place.path, site)?;
                    let taken = self.project(
                        writeback.source.place.root.into(),
                        &steps(&program.paths[writeback.source.place.path as usize]),
                        site,
                    )?;
                    site.require(taken.is_empty(), HOLE)?;
                    self.overwrite(start + writeback.param);
                }
                if let super::Callee::Value(reg) = callee {
                    self.read(Owner::Local(reg), site)?;
                }
                for param in 0..count {
                    if !writebacks.iter().any(|writeback| writeback.param == param) {
                        self.read(Owner::Local(start + param), site)?;
                    }
                    self.overwrite(start + param);
                }
                self.shared(slots, site)?;
                for writeback in writebacks {
                    self.root_changed(writeback.source.place.root);
                }
                self.overwrite(dst);
            }
            Op::ScopeEnter | Op::Unreachable => {}
            Op::ScopeExit => self.shared(slots, site)?,
            Op::Assign(..)
            | Op::Load(..)
            | Op::Store(..)
            | Op::WritePath(..)
            | Op::Decompose(..)
            | Op::ReadPath(..)
            | Op::Some(..)
            | Op::IterElem(..) => unreachable!("verified operand domain"),
        }
        Ok(())
    }

    fn changed(&mut self, reg: Reg) {
        self.index_changed(reg, |cursor, reg| match cursor {
            Cursor::Before(at) | Cursor::Through(at) if at == reg => Cursor::Unknown,
            other => other,
        });
    }

    fn read(&self, owner: Owner, site: Site) -> Result<(), ExecutionError> {
        site.require(!self.owners.contains_key(&owner), HOLE)
    }

    fn overwrite(&mut self, reg: Reg) {
        self.owners.remove(&Owner::Local(reg));
        self.changed(reg);
    }

    fn get(&self, owner: Owner) -> Holes {
        self.owners.get(&owner).cloned().unwrap_or_default()
    }

    fn define(&mut self, reg: Reg, holes: Holes) {
        self.changed(reg);
        self.assign(Owner::Local(reg), holes);
    }

    fn consume(&mut self, reg: Reg, slots: &Slots<'_>) {
        if !(slots.cell)(reg) {
            self.owners.remove(&Owner::Local(reg));
        }
        self.changed(reg);
    }

    fn shallow(&self, owner: Owner, site: Site) -> Result<(), ExecutionError> {
        site.require(
            self.owners
                .get(&owner)
                .is_none_or(|holes| !holes.paths.contains::<[Step]>(&[])),
            HOLE,
        )
    }

    fn assign(&mut self, owner: Owner, holes: Holes) {
        if holes.is_empty() {
            self.owners.remove(&owner);
        } else {
            self.owners.insert(owner, holes);
        }
    }

    fn operands(&self, program: &Program, path: u32, site: Site) -> Result<(), ExecutionError> {
        for &proj in &program.paths[path as usize] {
            match proj {
                Proj::Field(_) => {}
                Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => {
                    self.read(Owner::Local(reg), site)?;
                }
            }
        }
        Ok(())
    }

    fn take(
        &mut self,
        owner: Owner,
        access: Vec<Step>,
        site: Site,
    ) -> Result<Holes, ExecutionError> {
        let taken = self.project(owner, &access, site)?;
        let holes = self.owners.entry(owner).or_default();
        holes
            .paths
            .retain(|hole| !matches!(relation(&access, hole), Relation::Encloses { exact: true }));
        if access.is_empty() {
            holes.cursor = None;
        }
        holes.paths.insert(access);
        Ok(taken)
    }

    fn root_changed(&mut self, root: Root) {
        if let Root::Local(reg) = root {
            self.changed(reg);
        }
    }

    fn project(&self, owner: Owner, access: &[Step], site: Site) -> Result<Holes, ExecutionError> {
        let mut projected = Holes::default();
        let Some(holes) = self.owners.get(&owner) else {
            return Ok(projected);
        };
        for hole in &holes.paths {
            match relation(access, hole) {
                Relation::Disjoint => {}
                Relation::Encloses { .. } => {
                    projected.paths.insert(hole[access.len()..].to_vec());
                }
                Relation::Same { .. } | Relation::Inside => site.require(false, HOLE)?,
            }
        }
        if let Some(cursor) = holes.cursor {
            site.require(access.is_empty(), HOLE)?;
            projected.cursor = Some(cursor);
        }
        Ok(projected)
    }

    fn store(&mut self, root: Root, holes: Holes) {
        match root {
            Root::Local(reg) => self.define(reg, holes),
            Root::Capture(_) => self.assign(root.into(), holes),
        }
    }

    fn iterate(
        &mut self,
        collection: Reg,
        cursor: Reg,
        site: Site,
    ) -> Result<Holes, ExecutionError> {
        let owner = Owner::Local(collection);
        let mut taken = Holes::default();
        if let Some(holes) = self.owners.get(&owner) {
            site.require(
                holes
                    .cursor
                    .is_none_or(|current| current == Cursor::Before(cursor)),
                CURSOR,
            )?;
            let access = [Step::Element(Some(cursor))];
            for hole in &holes.paths {
                match relation(&access, hole) {
                    Relation::Disjoint => {}
                    Relation::Encloses { .. } => {
                        taken.paths.insert(hole[1..].to_vec());
                    }
                    Relation::Same { .. } | Relation::Inside => site.require(false, HOLE)?,
                }
            }
        }
        self.owners.entry(owner).or_default().cursor = Some(Cursor::Through(cursor));
        Ok(taken)
    }

    fn index_changed(&mut self, reg: Reg, cursor: fn(Cursor, Reg) -> Cursor) {
        for holes in self.owners.values_mut() {
            if holes
                .paths
                .iter()
                .any(|path| path.contains(&Step::Element(Some(reg))))
            {
                holes.paths = std::mem::take(&mut holes.paths)
                    .into_iter()
                    .map(|mut path| {
                        for step in &mut path {
                            if *step == Step::Element(Some(reg)) {
                                *step = Step::Element(None);
                            }
                        }
                        path
                    })
                    .collect();
            }
            if let Some(current) = holes.cursor {
                holes.cursor = Some(cursor(current, reg));
            }
        }
    }

    fn write(
        &mut self,
        owner: Owner,
        access: &[Step],
        nested: Holes,
        site: Site,
    ) -> Result<(), ExecutionError> {
        if let Some(holes) = self.owners.get_mut(&owner) {
            for hole in &holes.paths {
                site.require(!matches!(relation(access, hole), Relation::Inside), HOLE)?;
            }
            holes.paths.retain(|hole| {
                !matches!(
                    relation(access, hole),
                    Relation::Encloses { exact: true } | Relation::Same { exact: true }
                )
            });
            if holes.cursor.is_some() {
                site.require(access.len() <= 1, HOLE)?;
                if access.is_empty() {
                    holes.cursor = None;
                }
            }
        }
        if !nested.is_empty() {
            let holes = self.owners.entry(owner).or_default();
            for path in nested.paths {
                let mut full = access.to_vec();
                full.extend(path);
                full.truncate(DEPTH);
                holes.paths.insert(full);
            }
            if let Some(cursor) = nested.cursor {
                if access.is_empty() {
                    holes.cursor = Some(holes.cursor.map_or(cursor, |ours| ours.join(cursor)));
                } else {
                    let mut full = access.to_vec();
                    full.push(Step::Element(None));
                    full.truncate(DEPTH);
                    holes.paths.insert(full);
                }
            }
        }
        if self.owners.get(&owner).is_some_and(Holes::is_empty) {
            self.owners.remove(&owner);
        }
        Ok(())
    }
}

fn steps(path: &[Proj]) -> Vec<Step> {
    path.iter()
        .map(|proj| match *proj {
            Proj::Field(field) => Step::Field(field),
            Proj::Index(reg) | Proj::Key(reg) => Step::Element(Some(reg)),
            Proj::Slice(_) => Step::Element(None),
        })
        .collect()
}

fn relation(access: &[Step], hole: &[Step]) -> Relation {
    let mut exact = true;
    for (access, hole) in access.iter().zip(hole) {
        match (access, hole) {
            (Step::Field(access), Step::Field(hole)) if access != hole => {
                return Relation::Disjoint;
            }
            (Step::Field(_), Step::Field(_)) => {}
            (Step::Element(Some(access)), Step::Element(Some(hole))) if access == hole => {}
            _ => exact = false,
        }
    }
    match access.len().cmp(&hole.len()) {
        std::cmp::Ordering::Less => Relation::Encloses { exact },
        std::cmp::Ordering::Equal => Relation::Same { exact },
        std::cmp::Ordering::Greater => Relation::Inside,
    }
}

#[cfg(test)]
mod tests;
