use std::collections::{BTreeMap, BTreeSet};

use crate::vm::code::{Mode, Place, Writeback, binary, constant, local_operand, operand, unary};

use super::{Callee, CaptureSrc, CodeLocation, ExecutionError, Op, Program, Proj, Reg, Root};

const HOLE: &str = "a place read does not reach an unfilled hole";
const CURSOR: &str = "a consuming iteration takes only elements past its cursor";
const SHARED: &str = "no shared cell or capture holds a hole while other code can run";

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
    /// A slice window named by a range register unchanged since.
    Window(Reg),
}

/// Elements a consuming iteration may already have taken.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cursor {
    Before(Reg),
    Through(Reg),
    Unknown,
}

impl Cursor {
    #[must_use]
    pub(super) fn meet(self, other: Self) -> Self {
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
                let met = ours.cursor.map_or(cursor, |ours| ours.meet(cursor));
                changed |= ours.cursor != Some(met);
                ours.cursor = Some(met);
            }
        }
        changed
    }

    pub(super) fn read_local(&self, reg: Reg, site: CodeLocation) -> Result<(), ExecutionError> {
        self.read(Owner::Local(reg), site)
    }

    pub(super) fn shared(
        &self,
        slots: &Slots<'_>,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        site.require(
            self.owners.keys().all(|owner| match *owner {
                Owner::Local(reg) => !(slots.may_cell)(reg),
                Owner::Capture(_) => false,
            }),
            SHARED,
        )
    }

    #[expect(clippy::too_many_lines, reason = "one arm per bytecode instruction")]
    #[expect(
        clippy::unnested_or_patterns,
        reason = "an instruction family macro sits beside single instructions"
    )]
    pub(super) fn step(
        &mut self,
        program: &Program,
        op: Op,
        site: CodeLocation,
        slots: &Slots<'_>,
    ) -> Result<(), ExecutionError> {
        if self.owners.is_empty() && !opens_hole(op) {
            return Ok(());
        }
        match op {
            constant!(dst) => self.overwrite(dst),
            Op::ConstRef(dst, _) | Op::CallDefault(dst, _) => {
                self.shared(slots, site)?;
                self.overwrite(dst);
            }
            Op::Assign(dst, local_operand!(src, Mode::Copy)) => {
                let holes = self.get(Owner::Local(src));
                self.define(dst, holes);
            }
            Op::Assign(dst, local_operand!(src, Mode::Move)) => {
                let holes = self.get(Owner::Local(src));
                self.consume(src, slots);
                self.define(dst, holes);
            }
            unary!(dst, src)
            | Op::Format(dst, src, _)
            | Op::Some(dst, local_operand!(src, Mode::Copy)) => {
                self.read(Owner::Local(src), site)?;
                self.overwrite(dst);
            }
            Op::Some(dst, local_operand!(src, Mode::Move)) => {
                self.read(Owner::Local(src), site)?;
                self.consume(src, slots);
                self.overwrite(dst);
            }
            Op::IterLen(dst, src) | Op::IsVariant(dst, src, _, _) => {
                self.shallow(Owner::Local(src), site)?;
                self.overwrite(dst);
            }
            Op::Release(reg) => self.consume(reg, slots),
            Op::Decompose(dst, operand!(root, 0, Mode::Move), _) => {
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
            Op::Load(dst, operand!(root, 0, Mode::Copy | Mode::Borrow)) => {
                let holes = self.get(root.into());
                self.define(dst, holes);
            }
            Op::Load(dst, operand!(root, 0, Mode::Move)) => {
                let holes = self.get(root.into());
                if let Root::Local(reg) = root {
                    self.consume(reg, slots);
                }
                self.define(dst, holes);
            }
            Op::Load(dst, operand!(root, path, mode)) => {
                self.operands(program, path, site)?;
                let path = steps(&program.paths[path as usize]);
                let holes = if mode == Mode::Move {
                    let holes = self.take(root.into(), path, site)?;
                    self.root_changed(root);
                    holes
                } else {
                    self.project(root.into(), &path, site)?
                };
                self.define(dst, holes);
            }
            Op::Store(Place { root, path: 0 }, local_operand!(src, Mode::Copy)) => {
                let holes = self.get(Owner::Local(src));
                self.store(root, holes);
            }
            Op::Store(Place { root, path: 0 }, local_operand!(src, Mode::Move)) => {
                let holes = self.get(Owner::Local(src));
                self.consume(src, slots);
                self.store(root, holes);
            }
            binary!(dst, left, right) => {
                self.read(Owner::Local(left), site)?;
                self.read(Owner::Local(right), site)?;
                self.overwrite(dst);
            }
            Op::IterElem(dst, local_operand!(src, Mode::Copy), index) => {
                self.read(Owner::Local(index), site)?;
                let access = [Step::Element(Some(index))];
                let holes = self.project(Owner::Local(src), &access, site)?;
                self.define(dst, holes);
            }
            Op::IterElem(dst, local_operand!(src, Mode::Move), index) => {
                self.read(Owner::Local(index), site)?;
                let holes = self.iterate(src, index, site)?;
                self.define(dst, holes);
            }
            Op::Jump(target) | Op::BackEdge(target) => {
                if Some(target) <= site.pc {
                    self.shared(slots, site)?;
                }
            }
            Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) => {
                self.read(Owner::Local(reg), site)?;
            }
            Op::JumpIfIntGe(left, right, _) => {
                self.read(Owner::Local(left), site)?;
                self.read(Owner::Local(right), site)?;
            }
            Op::IncrementInt(reg, _) => {
                self.read(Owner::Local(reg), site)?;
                self.owners.remove(&Owner::Local(reg));
                self.index_changed(reg, |cursor, reg| match cursor {
                    Cursor::Through(index) if index == reg => Cursor::Before(index),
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
            Op::Spawn(dst, closure) | Op::Supervise(dst, closure, None) => {
                self.read(Owner::Local(closure), site)?;
                self.shared(slots, site)?;
                self.overwrite(closure);
                self.overwrite(dst);
            }
            Op::Supervise(dst, closure, Some(policy)) => {
                self.read(Owner::Local(closure), site)?;
                self.read(Owner::Local(policy), site)?;
                self.shared(slots, site)?;
                self.overwrite(closure);
                self.overwrite(policy);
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
                self.take_window(start, count, site)?;
                self.overwrite(dst);
            }
            Op::MapLit(dst, start, pairs, displaced) => {
                self.take_window(start, pairs * 2, site)?;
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
                    self.capture(capture, site, slots)?;
                }
                self.overwrite(dst);
            }
            Op::ReadPath(dst, local_operand!(src, path, mode @ (Mode::Copy | Mode::Move))) => {
                self.operands(program, path, site)?;
                let path = &program.paths[path as usize];
                let holes = self.project(Owner::Local(src), &steps(path), site)?;
                if mode == Mode::Move && !(slots.borrowed)(src) {
                    self.take(Owner::Local(src), steps(path), site)?;
                    self.root_changed(Root::Local(src));
                }
                self.define(dst, holes);
            }
            Op::WritePath(
                Place { root, path },
                local_operand!(src, mode @ (Mode::Copy | Mode::Move)),
            ) => {
                self.operands(program, path, site)?;
                let holes = self.get(Owner::Local(src));
                if mode == Mode::Move {
                    self.consume(src, slots);
                }
                self.write_root(root, &program.paths[path as usize], holes, site)?;
            }
            Op::TupleWrite(root, path, src, source_path, _) => {
                self.operands(program, path, site)?;
                let source = steps(&program.paths[source_path as usize]);
                let holes = self.take(Owner::Local(src), source, site)?;
                self.changed(src);
                self.write_root(root, &program.paths[path as usize], holes, site)?;
            }
            Op::CheckPlace(root, path) => {
                if !program.paths[path as usize].is_empty() {
                    self.operands(program, path, site)?;
                    self.project(root.into(), &steps(&program.paths[path as usize]), site)?;
                }
            }
            Op::Call(dst, callee, start, count, writebacks) => {
                let writebacks = &program.writebacks[writebacks as usize];
                self.call(program, writebacks, callee, start, count, site)?;
                self.shared(slots, site)?;
                for writeback in writebacks {
                    self.root_changed(writeback.source.place.root);
                }
                self.overwrite(dst);
            }
            Op::ScopeEnter | Op::Unreachable => {}
            Op::ScopeExit => self.shared(slots, site)?,
            Op::Assign(..)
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
            Cursor::Before(index) | Cursor::Through(index) if index == reg => Cursor::Unknown,
            other => other,
        });
    }

    fn read(&self, owner: Owner, site: CodeLocation) -> Result<(), ExecutionError> {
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

    fn shallow(&self, owner: Owner, site: CodeLocation) -> Result<(), ExecutionError> {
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

    fn operands(
        &self,
        program: &Program,
        path: u32,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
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
        site: CodeLocation,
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

    fn project(
        &self,
        owner: Owner,
        access: &[Step],
        site: CodeLocation,
    ) -> Result<Holes, ExecutionError> {
        let mut projected = Holes::default();
        let Some(holes) = self.owners.get(&owner) else {
            return Ok(projected);
        };
        project_paths(holes, access, &mut projected, site)?;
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
        site: CodeLocation,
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
            project_paths(holes, &[Step::Element(Some(cursor))], &mut taken, site)?;
        }
        self.owners.entry(owner).or_default().cursor = Some(Cursor::Through(cursor));
        Ok(taken)
    }

    fn index_changed(&mut self, reg: Reg, cursor: fn(Cursor, Reg) -> Cursor) {
        for holes in self.owners.values_mut() {
            if holes
                .paths
                .iter()
                .any(|path| path.iter().any(|step| names(*step, reg)))
            {
                holes.paths = std::mem::take(&mut holes.paths)
                    .into_iter()
                    .map(|path| forget_element(path, reg))
                    .collect();
            }
            if let Some(current) = holes.cursor {
                holes.cursor = Some(cursor(current, reg));
            }
        }
    }

    fn take_window(
        &mut self,
        start: Reg,
        count: u32,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        for reg in start..start + count {
            self.read(Owner::Local(reg), site)?;
            self.overwrite(reg);
        }
        Ok(())
    }

    fn capture(
        &mut self,
        capture: CaptureSrc,
        site: CodeLocation,
        slots: &Slots<'_>,
    ) -> Result<(), ExecutionError> {
        match capture {
            CaptureSrc::Shared(Root::Local(reg))
            | CaptureSrc::Boxed(Root::Local(reg))
            | CaptureSrc::Snapshot(local_operand!(reg, Mode::Copy)) => {
                self.read(Owner::Local(reg), site)
            }
            CaptureSrc::Snapshot(local_operand!(reg, Mode::Move)) => {
                self.read(Owner::Local(reg), site)?;
                self.consume(reg, slots);
                Ok(())
            }
            CaptureSrc::Shared(Root::Capture(index))
            | CaptureSrc::Boxed(Root::Capture(index))
            | CaptureSrc::Snapshot(operand!(Root::Capture(index), 0, Mode::Copy | Mode::Move)) => {
                self.read(Owner::Capture(index), site)
            }
            CaptureSrc::Snapshot(_) => unreachable!("verified snapshot operand"),
        }
    }

    fn write_root(
        &mut self,
        root: Root,
        path: &[Proj],
        holes: Holes,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        self.write(root.into(), &steps(path), holes, site)?;
        self.root_changed(root);
        Ok(())
    }

    fn call(
        &mut self,
        program: &Program,
        writebacks: &[Writeback],
        callee: Callee,
        start: Reg,
        count: u32,
        site: CodeLocation,
    ) -> Result<(), ExecutionError> {
        for writeback in writebacks {
            let place = writeback.source.place;
            self.operands(program, place.path, site)?;
            let access = steps(&program.paths[place.path as usize]);
            let taken = self.project(place.root.into(), &access, site)?;
            site.require(taken.is_empty(), HOLE)?;
            self.overwrite(start + writeback.param);
        }
        if let Callee::Value(reg) | Callee::Bound(reg, _) = callee {
            self.read(Owner::Local(reg), site)?;
        }
        for reg in start + count..start + program.call_window(callee, count) {
            self.overwrite(reg);
        }
        for param in 0..count {
            if !writebacks.iter().any(|writeback| writeback.param == param) {
                self.read(Owner::Local(start + param), site)?;
            }
            self.overwrite(start + param);
        }
        Ok(())
    }

    fn write(
        &mut self,
        owner: Owner,
        access: &[Step],
        nested: Holes,
        site: CodeLocation,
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
                    holes.cursor = Some(holes.cursor.map_or(cursor, |ours| ours.meet(cursor)));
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

fn opens_hole(op: Op) -> bool {
    matches!(
        op,
        Op::Load(_, operand!(_, _, Mode::Move))
            | Op::ReadPath(_, local_operand!(_, _, Mode::Move))
            | Op::Decompose(_, operand!(Root::Capture(_), 0, Mode::Move), _)
            | Op::TupleWrite(..)
            | Op::IterElem(_, operand!(_, _, Mode::Move), _)
    )
}

fn steps(path: &[Proj]) -> Vec<Step> {
    path.iter()
        .map(|proj| match *proj {
            Proj::Field(field) => Step::Field(field),
            Proj::Index(reg) | Proj::Key(reg) => Step::Element(Some(reg)),
            Proj::Slice(reg) => Step::Window(reg),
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
            (Step::Window(access), Step::Window(hole)) if access == hole => {}
            _ => exact = false,
        }
    }
    match access.len().cmp(&hole.len()) {
        std::cmp::Ordering::Less => Relation::Encloses { exact },
        std::cmp::Ordering::Equal => Relation::Same { exact },
        std::cmp::Ordering::Greater => Relation::Inside,
    }
}

fn project_paths(
    holes: &Holes,
    access: &[Step],
    projected: &mut Holes,
    site: CodeLocation,
) -> Result<(), ExecutionError> {
    for hole in &holes.paths {
        match relation(access, hole) {
            Relation::Disjoint => {}
            Relation::Encloses { .. } => {
                projected.paths.insert(hole[access.len()..].to_vec());
            }
            Relation::Same { .. } | Relation::Inside => site.require(false, HOLE)?,
        }
    }
    Ok(())
}

fn names(step: Step, reg: Reg) -> bool {
    matches!(step, Step::Element(Some(named)) | Step::Window(named) if named == reg)
}

fn forget_element(mut path: Vec<Step>, reg: Reg) -> Vec<Step> {
    for step in &mut path {
        if names(*step, reg) {
            *step = Step::Element(None);
        }
    }
    path
}
