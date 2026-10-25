//! WIR-M ownership insertion.
//!
//! Source moves remain fixed; liveness strengthens copies and retires residues.

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use super::code::{
    Body, Callee, CaptureSrc, CleanupPlan, Op, PlanKind, Program, Proj, Reg, Root, Writeback,
    resume_plan,
};

use super::code::OwnershipClass;

#[cfg(debug_assertions)]
mod invariants;

pub(crate) struct OwnershipFlow {
    entries: Vec<(usize, Vec<OwnershipClass>)>,
}

fn block_starts(body: &Body) -> Vec<usize> {
    let mut starts = std::collections::BTreeSet::from([0]);
    for (pc, op) in body.code.iter().enumerate() {
        if matches!(
            op,
            Op::Jump(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
                | Op::IncrementInt(..)
                | Op::Return(..)
                | Op::Panic(..)
                | Op::Unreachable
        ) {
            starts.extend(
                successors(&body.code, pc)
                    .into_iter()
                    .filter(|&next| next < body.code.len()),
            );
            if pc + 1 < body.code.len() {
                starts.insert(pc + 1);
            }
        }
    }
    starts.into_iter().collect()
}

impl OwnershipFlow {
    pub(crate) fn new(program: &Program, body: &Body) -> Self {
        let starts = block_starts(body);
        let mut states = vec![None; starts.len()];
        let mut initial = vec![OwnershipClass::None; body.registers as usize];
        for (slot, param) in body.params.iter().enumerate() {
            initial[slot] = param.ownership;
        }
        states[0] = Some(initial);
        let mut queue = std::collections::VecDeque::from([0]);
        while let Some(block) = queue.pop_front() {
            let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
            let mut state = states[block].clone().expect("a scheduled ownership block");
            for pc in starts[block]..end {
                Self::step(program, body, pc, &mut state);
            }
            if end == 0 {
                continue;
            }
            for next in successors(&body.code, end - 1) {
                if next >= body.code.len() {
                    continue;
                }
                let target = starts
                    .binary_search(&next)
                    .expect("a successor starts a block");
                let changed = match &mut states[target] {
                    None => {
                        states[target] = Some(state.clone());
                        true
                    }
                    Some(previous) => {
                        let mut changed = false;
                        for (old, new) in previous.iter_mut().zip(&state) {
                            let joined = match (*old, *new) {
                                (OwnershipClass::Linear, _) | (_, OwnershipClass::Linear) => {
                                    OwnershipClass::Linear
                                }
                                (OwnershipClass::Counted, _) | (_, OwnershipClass::Counted) => {
                                    OwnershipClass::Counted
                                }
                                _ => OwnershipClass::None,
                            };
                            changed |= *old != joined;
                            *old = joined;
                        }
                        changed
                    }
                };
                if changed && !queue.contains(&target) {
                    queue.push_back(target);
                }
            }
        }
        Self {
            entries: starts
                .into_iter()
                .zip(states)
                .map(|(pc, state)| {
                    (
                        pc,
                        state
                            .unwrap_or_else(|| vec![OwnershipClass::None; body.registers as usize]),
                    )
                })
                .collect(),
        }
    }

    pub(crate) fn state_before(
        &self,
        program: &Program,
        body: &Body,
        pc: usize,
    ) -> Vec<OwnershipClass> {
        let block = self
            .entries
            .partition_point(|(start, _)| *start <= pc)
            .saturating_sub(1);
        let (start, entry) = &self.entries[block];
        let mut state = entry.clone();
        for at in *start..pc {
            Self::step(program, body, at, &mut state);
        }
        state
    }

    pub(crate) fn walk(
        &self,
        program: &Program,
        body: &Body,
        mut visit: impl FnMut(usize, &[OwnershipClass]),
    ) {
        for (block, (start, entry)) in self.entries.iter().enumerate() {
            let end = self
                .entries
                .get(block + 1)
                .map(|(pc, _)| *pc)
                .unwrap_or(body.code.len());
            let mut state = entry.clone();
            for pc in *start..end {
                visit(pc, &state);
                Self::step(program, body, pc, &mut state);
            }
        }
    }

    fn step(program: &Program, body: &Body, pc: usize, state: &mut [OwnershipClass]) {
        let op = body.code[pc];
        let stored = match op {
            Op::TupleWrite(Root::Local(dst), 0, _, _, ownership) => Some((dst, ownership)),
            Op::Store(
                Place {
                    root: Root::Local(dst),
                    path: 0,
                },
                operand,
            ) => {
                let class = match operand.place.root {
                    Root::Local(src) => state[src as usize],
                    Root::Capture(src) => body.captures[src as usize].ownership,
                };
                Some((dst, class))
            }
            _ => None,
        };
        let restored: Vec<_> = match op {
            Op::Call(_, _, _, _, table) => program.writebacks[table as usize]
                .iter()
                .filter_map(|wb| match wb.source.place.root {
                    Root::Local(reg) if program.paths[wb.source.place.path as usize].is_empty() => {
                        Some((reg, state[reg as usize]))
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        for reg in 0..state.len() as Reg {
            if consumes(op, reg, &program.captures) || clears(op, reg) {
                state[reg as usize] = OwnershipClass::None;
            }
        }
        if let Op::Cleanup(_, plan) = op {
            for drop in &program.cleanups[plan as usize].entries {
                state[drop.slot as usize] = OwnershipClass::None;
            }
        }
        if let Some(dst) = op.assigned_reg()
            && !matches!(op, Op::Store(..))
        {
            state[dst as usize] = body.result_ownership[pc];
        }
        if let Some((dst, class)) = stored {
            state[dst as usize] = class;
        }
        for (reg, class) in restored {
            state[reg as usize] = class;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Acquisition {
    pub pc: usize,
    pub reg: Reg,
    pub binding: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct PhysicalOwner {
    drop: super::code::CleanupDrop,
    acquired: usize,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct PhysicalState {
    owners: Vec<PhysicalOwner>,
    /// The register holding the argument a `close` retires, which no plan names.
    retiring: Option<Reg>,
}

struct PhysicalInput<'a> {
    body: &'a Body,
    paths: &'a [Vec<Proj>],
    captures: &'a [Vec<CaptureSrc>],
    writebacks: &'a [Vec<Writeback>],
    cleanups: &'a [CleanupPlan],
    acquisitions: &'a std::collections::HashMap<usize, Vec<Acquisition>>,
    bindings: &'a std::collections::HashMap<Reg, usize>,
}

impl PhysicalState {
    fn initial(body: &Body) -> Self {
        let retiring = body.retires_argument.then_some(0);
        Self {
            retiring,
            owners: body
                .params
                .iter()
                .enumerate()
                .rev()
                .filter(|(reg, param)| param.owns_linear() && retiring != Some(*reg as Reg))
                .map(|(reg, _)| PhysicalOwner {
                    drop: super::code::CleanupDrop {
                        slot: reg as Reg,
                        moved: Vec::new(),
                    },
                    acquired: reg,
                })
                .collect(),
        }
    }

    fn take(&mut self, reg: Reg) -> Option<PhysicalOwner> {
        let index = self
            .owners
            .iter()
            .position(|owner| owner.drop.slot == reg)?;
        Some(self.owners.remove(index))
    }

    fn acquire(&mut self, reg: Reg, acquired: usize) {
        self.take(reg);
        self.owners.push(PhysicalOwner {
            drop: super::code::CleanupDrop {
                slot: reg,
                moved: Vec::new(),
            },
            acquired,
        });
        self.sort();
    }

    fn sort(&mut self) {
        self.owners
            .sort_by_key(|owner| std::cmp::Reverse(owner.acquired));
    }

    fn selected(&mut self, root: Root, path: &[Proj], refill: bool) {
        let Root::Local(reg) = root else {
            return;
        };
        let Some(owner) = self.owners.iter_mut().find(|owner| owner.drop.slot == reg) else {
            return;
        };
        let Some(fields) = path
            .iter()
            .map(|projection| match projection {
                Proj::Field(field) => Some(*field),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        owner.drop.moved.retain(|moved| !moved.starts_with(&fields));
        if !refill {
            owner.drop.moved.push(fields);
        }
    }

    /// The moved paths below a part that moves out whole, relative to it.
    fn carried(&self, input: &PhysicalInput<'_>, operand: Operand) -> Vec<Vec<u32>> {
        let (OperandMode::Move, Root::Local(reg)) = (operand.mode, operand.place.root) else {
            return Vec::new();
        };
        let Some(fields) = input.paths[operand.place.path as usize]
            .iter()
            .map(|projection| match projection {
                Proj::Field(field) => Some(*field),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return Vec::new();
        };
        self.owners
            .iter()
            .find(|owner| owner.drop.slot == reg)
            .map_or_else(Vec::new, |owner| {
                owner
                    .drop
                    .moved
                    .iter()
                    .filter(|moved| moved.len() > fields.len() && moved.starts_with(&fields))
                    .map(|moved| moved[fields.len()..].to_vec())
                    .collect()
            })
    }

    fn move_operand(
        &mut self,
        input: &PhysicalInput<'_>,
        operand: Operand,
    ) -> Option<PhysicalOwner> {
        if operand.mode != OperandMode::Move {
            return None;
        }
        let path = &input.paths[operand.place.path as usize];
        if path.is_empty() {
            match operand.place.root {
                Root::Local(reg) => self.take(reg),
                Root::Capture(_) => None,
            }
        } else {
            self.selected(operand.place.root, path, false);
            None
        }
    }

    fn write(
        &mut self,
        input: &PhysicalInput<'_>,
        target: Place,
        owner: Option<PhysicalOwner>,
        class: OwnershipClass,
        pc: usize,
    ) {
        let path = &input.paths[target.path as usize];
        if path.is_empty() {
            if let Root::Local(reg) = target.root {
                self.take(reg);
                if class == OwnershipClass::Linear {
                    let acquired = input
                        .bindings
                        .get(&reg)
                        .copied()
                        .or_else(|| owner.as_ref().map(|owner| owner.acquired))
                        .unwrap_or(input.body.params.len() + pc + 1);
                    let moved = owner.map_or_else(Vec::new, |owner| owner.drop.moved);
                    self.owners.push(PhysicalOwner {
                        drop: super::code::CleanupDrop { slot: reg, moved },
                        acquired,
                    });
                    self.sort();
                }
            }
        } else {
            self.selected(target.root, path, true);
        }
    }

    fn transfer(&mut self, input: &PhysicalInput<'_>, pc: usize) {
        let op = input.body.code[pc];
        let result_class = input.body.result_ownership[pc];
        let acquired = input.body.params.len() + pc + 1;
        match op {
            Op::Load(dst, source)
            | Op::ReadPath(dst, source)
            | Op::Assign(dst, source)
            | Op::Decompose(dst, source, _) => {
                let retired = source.mode == OperandMode::Move
                    && input.paths[source.place.path as usize].is_empty()
                    && self
                        .retiring
                        .is_some_and(|reg| source.place.root == Root::Local(reg));
                if retired {
                    self.retiring = None;
                }
                let carried = self.carried(input, source);
                let owner = self.move_operand(input, source);
                self.take(dst);
                if retired && !matches!(op, Op::Decompose(..)) {
                    self.retiring = Some(dst);
                } else if result_class == OwnershipClass::Linear
                    && source.mode != OperandMode::Borrow
                {
                    if let Some(mut owner) = owner {
                        owner.drop.slot = dst;
                        self.owners.push(owner);
                        self.sort();
                    } else {
                        self.acquire(dst, acquired);
                        if let Some(owner) =
                            self.owners.iter_mut().find(|owner| owner.drop.slot == dst)
                        {
                            owner.drop.moved = carried;
                        }
                    }
                }
            }
            Op::Store(target, source) | Op::WritePath(target, source) => {
                let owner = self.move_operand(input, source);
                let class = if owner.is_some() {
                    OwnershipClass::Linear
                } else {
                    OwnershipClass::None
                };
                self.write(input, target, owner, class, pc);
            }
            Op::TupleWrite(root, path, source, selected, class) => {
                self.selected(Root::Local(source), &input.paths[selected as usize], false);
                self.write(input, Place { root, path }, None, class, pc);
            }
            Op::Cleanup(_, cleanup) => {
                for drop in &input.cleanups[cleanup as usize].entries {
                    self.take(drop.slot);
                }
            }
            Op::IterElem(dst, _, _) => {
                self.take(dst);
                if result_class == OwnershipClass::Linear {
                    self.acquire(dst, acquired);
                }
            }
            Op::Call(dst, _, start, count, _) => {
                self.owners
                    .retain(|owner| !in_range(owner.drop.slot, start, count));
                if result_class == OwnershipClass::Linear {
                    self.acquire(dst, acquired);
                }
            }
            _ => {
                self.owners
                    .retain(|owner| !consumes(op, owner.drop.slot, input.captures));
                if let Some(dst) = op.assigned_reg() {
                    self.take(dst);
                    if result_class == OwnershipClass::Linear {
                        self.acquire(dst, acquired);
                    }
                }
            }
        }
        if let Some(events) = input.acquisitions.get(&pc) {
            for event in events {
                if let Some(owner) = self
                    .owners
                    .iter_mut()
                    .find(|owner| owner.drop.slot == event.reg)
                {
                    owner.acquired = acquired;
                }
            }
            self.sort();
        }
    }

    fn call_transfer(&mut self, input: &PhysicalInput<'_>, start: Reg, count: u32, table: u32) {
        self.owners
            .retain(|owner| !in_range(owner.drop.slot, start, count));
        for writeback in &input.writebacks[table as usize] {
            self.move_operand(input, writeback.source);
        }
    }

    fn restore(&mut self, input: &PhysicalInput<'_>, before: &Self, writeback: &Writeback) {
        if writeback.source.mode != OperandMode::Move {
            return;
        }
        let target = writeback.source.place;
        if input.paths[target.path as usize].is_empty() {
            if let Root::Local(reg) = target.root {
                self.take(reg);
                if let Some(owner) = before.owners.iter().find(|owner| owner.drop.slot == reg) {
                    self.owners.push(owner.clone());
                    self.sort();
                }
            }
        } else {
            self.selected(target.root, &input.paths[target.path as usize], true);
        }
    }

    fn entries(&self, anchor: &CleanupPlan) -> Vec<super::code::CleanupDrop> {
        if anchor.entries.len() == self.owners.len()
            && self.owners.iter().all(|owner| {
                anchor
                    .entries
                    .iter()
                    .any(|drop| drop.slot == owner.drop.slot)
            })
        {
            anchor
                .entries
                .iter()
                .map(|drop| {
                    self.owners
                        .iter()
                        .find(|owner| owner.drop.slot == drop.slot)
                        .unwrap()
                        .drop
                        .clone()
                })
                .collect()
        } else {
            self.owners.iter().map(|owner| owner.drop.clone()).collect()
        }
    }

    fn join(&mut self, other: &Self) -> bool {
        let previous = self.clone();
        self.retiring = self.retiring.or(other.retiring);
        for incoming in &other.owners {
            if let Some(owner) = self
                .owners
                .iter_mut()
                .find(|owner| owner.drop.slot == incoming.drop.slot)
            {
                owner.acquired = owner.acquired.max(incoming.acquired);
                for path in &incoming.drop.moved {
                    if !owner.drop.moved.contains(path) {
                        owner.drop.moved.push(path.clone());
                    }
                }
            } else {
                self.owners.push(incoming.clone());
            }
        }
        self.sort();
        *self != previous
    }
}

pub(crate) fn annotate_disposition(
    program: &mut Program,
    id: super::code::BodyId,
    events: &[Acquisition],
    plans: &mut std::collections::HashMap<CleanupPlan, u32>,
) {
    fn intern(
        cleanups: &mut Vec<CleanupPlan>,
        plans: &mut std::collections::HashMap<CleanupPlan, u32>,
        entries: Vec<super::code::CleanupDrop>,
        kind: PlanKind,
        retiring: Option<Reg>,
    ) -> u32 {
        let plan = CleanupPlan {
            retiring,
            entries,
            kind,
            vacancies: Vec::new(),
        };
        if let Some(&index) = plans.get(&plan) {
            return index;
        }
        let index = cleanups.len() as u32;
        cleanups.push(plan.clone());
        plans.insert(plan, index);
        index
    }
    let mut acquisitions = std::collections::HashMap::<usize, Vec<Acquisition>>::new();
    let mut bindings: std::collections::HashMap<Reg, usize> = program
        .body(id)
        .params
        .iter()
        .enumerate()
        .filter(|(_, param)| param.owns_linear())
        .map(|(reg, _)| (reg as Reg, reg))
        .collect();
    for event in events {
        acquisitions.entry(event.pc).or_default().push(*event);
        if event.binding {
            bindings.insert(event.reg, program.body(id).params.len() + event.pc + 1);
        }
    }
    let starts = block_starts(program.body(id));
    let body = &program.bodies[id.0 as usize];
    let mut states = vec![None::<PhysicalState>; starts.len()];
    states[0] = Some(PhysicalState::initial(body));
    let mut queue = std::collections::VecDeque::from([0]);
    while let Some(block) = queue.pop_front() {
        let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
        let mut state = states[block]
            .clone()
            .expect("a scheduled physical ownership block");
        let input = PhysicalInput {
            body,
            paths: &program.paths,
            captures: &program.captures,
            writebacks: &program.writebacks,
            cleanups: &program.cleanups,
            acquisitions: &acquisitions,
            bindings: &bindings,
        };
        for pc in starts[block]..end {
            state.transfer(&input, pc);
        }
        if end == 0 {
            continue;
        }
        for successor in successors(&body.code, end - 1) {
            if successor >= body.code.len() {
                continue;
            }
            let target = starts
                .binary_search(&successor)
                .expect("a physical ownership block target");
            let changed = if let Some(previous) = &mut states[target] {
                previous.join(&state)
            } else {
                states[target] = Some(state.clone());
                true
            };
            if changed && !queue.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    let Program {
        bodies,
        cleanups,
        writebacks,
        paths,
        captures,
        ..
    } = program;
    let body = &mut bodies[id.0 as usize];
    for (block, &start) in starts.iter().enumerate() {
        let end = starts.get(block + 1).copied().unwrap_or(body.code.len());
        let Some(mut state) = states[block].clone() else {
            continue;
        };
        for pc in start..end {
            let original = body.unwind[pc];
            let before = state.clone();
            let entries = before.entries(&cleanups[original as usize]);
            let op = body.code[pc];
            let mut delivery = None;
            let mut return_entries = Vec::new();
            {
                let input = PhysicalInput {
                    body,
                    paths,
                    captures,
                    writebacks,
                    cleanups,
                    acquisitions: &acquisitions,
                    bindings: &bindings,
                };
                if let Op::Call(_, _, window, count, table) = op {
                    let mut pending = before.clone();
                    pending.call_transfer(&input, window, count, table);
                    delivery = Some(pending.clone());
                    for writeback in &writebacks[table as usize] {
                        return_entries
                            .push(pending.entries(&cleanups[writeback.return_plan as usize]));
                        pending.restore(&input, &before, writeback);
                    }
                }
                state.transfer(&input, pc);
            }
            let kind = match op {
                Op::Call(..) => {
                    let pending = delivery.expect("a call transfer state");
                    let resume = intern(
                        cleanups,
                        plans,
                        pending.owners.into_iter().map(|owner| owner.drop).collect(),
                        PlanKind::Scope,
                        pending.retiring,
                    );
                    PlanKind::PendingCall { resume }
                }
                Op::Cleanup(..) => {
                    let resume = intern(
                        cleanups,
                        plans,
                        state
                            .owners
                            .iter()
                            .map(|owner| owner.drop.clone())
                            .collect(),
                        PlanKind::Scope,
                        state.retiring,
                    );
                    PlanKind::PendingCall { resume }
                }
                Op::MapLit(_, window, pairs, _) => {
                    let entries = before
                        .owners
                        .iter()
                        .filter(|owner| !in_range(owner.drop.slot, window, pairs * 2))
                        .map(|owner| owner.drop.clone())
                        .collect();
                    let resume = intern(cleanups, plans, entries, PlanKind::Scope, before.retiring);
                    PlanKind::PendingCall { resume }
                }
                _ => match cleanups[original as usize].kind {
                    PlanKind::PendingCall { resume }
                        if cleanups[resume as usize].retiring != before.retiring =>
                    {
                        let entries = cleanups[resume as usize].entries.clone();
                        let resume =
                            intern(cleanups, plans, entries, PlanKind::Scope, before.retiring);
                        PlanKind::PendingCall { resume }
                    }
                    kind => kind,
                },
            };
            body.unwind[pc] = intern(cleanups, plans, entries, kind, before.retiring);
            if let Op::Call(dst, callee, window, count, table) = op {
                let mut updated = writebacks[table as usize].clone();
                for (writeback, entries) in updated.iter_mut().zip(return_entries) {
                    writeback.return_plan =
                        intern(cleanups, plans, entries, PlanKind::Scope, before.retiring);
                }
                let index = if let Some(index) =
                    writebacks.iter().position(|existing| *existing == updated)
                {
                    index as u32
                } else {
                    let index = writebacks.len() as u32;
                    writebacks.push(updated);
                    index
                };
                body.code[pc] = Op::Call(dst, callee, window, count, index);
            }
        }
    }
}

pub(crate) fn annotate_vacancies(
    program: &mut Program,
    plans: &mut std::collections::HashMap<CleanupPlan, u32>,
) {
    fn step(
        program: &Program,
        body: &Body,
        pc: usize,
        classes: &[OwnershipClass],
        state: &mut Vec<Place>,
    ) {
        match body.code[pc] {
            Op::Load(
                _,
                Operand {
                    place,
                    mode: OperandMode::Move,
                },
            )
            | Op::ReadPath(
                _,
                Operand {
                    place,
                    mode: OperandMode::Move,
                },
            ) if matches!(
                program.paths[place.path as usize].last(),
                Some(Proj::Index(_))
            ) =>
            {
                let class = match place.root {
                    Root::Local(root) => classes[root as usize],
                    Root::Capture(root) => body.captures[root as usize].ownership,
                };
                if class == OwnershipClass::Linear && !state.contains(&place) {
                    state.push(place);
                }
            }
            Op::WritePath(Place { root, path }, _) | Op::TupleWrite(root, path, _, _, _) => {
                state.retain(|place| *place != Place { root, path });
            }
            Op::Cleanup(_, plan) => state.retain(|place| {
                !matches!(place.root, Root::Local(root)
                if program.cleanups[plan as usize].entries.iter().any(|drop| drop.slot == root))
            }),
            _ => {}
        }
    }
    fn decorate(
        program: &mut Program,
        plans: &mut std::collections::HashMap<CleanupPlan, u32>,
        plan: u32,
        vacancies: &[Place],
    ) -> u32 {
        if program.cleanups[plan as usize].vacancies == vacancies {
            return plan;
        }
        let mut claim = program.cleanups[plan as usize].clone();
        claim.vacancies = vacancies.to_vec();
        if let Some(index) = plans.get(&claim) {
            *index
        } else {
            let index = program.cleanups.len() as u32;
            program.cleanups.push(claim.clone());
            plans.insert(claim, index);
            index
        }
    }
    for index in 0..program.bodies.len() {
        let body = &program.bodies[index];
        let flow = OwnershipFlow::new(program, body);
        let mut entries = vec![None::<Vec<Place>>; flow.entries.len()];
        entries[0] = Some(Vec::new());
        let mut queue = std::collections::VecDeque::from([0]);
        while let Some(block) = queue.pop_front() {
            let start = flow.entries[block].0;
            let end = flow
                .entries
                .get(block + 1)
                .map(|entry| entry.0)
                .unwrap_or(body.code.len());
            let mut state = entries[block].clone().expect("scheduled vacancy block");
            let mut classes = flow.entries[block].1.clone();
            for pc in start..end {
                step(program, body, pc, &classes, &mut state);
                OwnershipFlow::step(program, body, pc, &mut classes);
            }
            if end == 0 {
                continue;
            }
            for next in successors(&body.code, end - 1) {
                if next >= body.code.len() {
                    continue;
                }
                let target = flow
                    .entries
                    .binary_search_by_key(&next, |entry| entry.0)
                    .expect("vacancy block target");
                let changed = match &mut entries[target] {
                    None => {
                        entries[target] = Some(state.clone());
                        true
                    }
                    Some(previous) => {
                        let old = previous.len();
                        for place in &state {
                            if !previous.contains(place) {
                                previous.push(*place);
                            }
                        }
                        previous.len() != old
                    }
                };
                if changed && !queue.contains(&target) {
                    queue.push_back(target);
                }
            }
        }
        let mut replacements = Vec::new();
        for (block, (start, initial)) in flow.entries.iter().enumerate() {
            let end = flow
                .entries
                .get(block + 1)
                .map(|entry| entry.0)
                .unwrap_or(body.code.len());
            let mut state = entries[block].clone().unwrap_or_default();
            let mut classes = initial.clone();
            for pc in *start..end {
                let mut transferred = state.clone();
                let mut returns = Vec::new();
                match body.code[pc] {
                    Op::Call(_, _, window, count, table) => {
                        transferred.retain(|place| !matches!(place.root, Root::Local(root) if in_range(root, window, count)));
                        for writeback in &program.writebacks[table as usize] {
                            let source = writeback.source;
                            if source.mode != OperandMode::Move { continue; }
                            let path = &program.paths[source.place.path as usize];
                            if path.is_empty() {
                                transferred.retain(|place| place.root != source.place.root);
                            } else if matches!(path.last(), Some(Proj::Index(_))) {
                                let class = match source.place.root {
                                    Root::Local(root) => classes[root as usize],
                                    Root::Capture(root) => body.captures[root as usize].ownership,
                                };
                                if class == OwnershipClass::Linear && !transferred.contains(&source.place) {
                                    transferred.push(source.place);
                                }
                            }
                        }
                        let mut restored = transferred.clone();
                        for writeback in &program.writebacks[table as usize] {
                            returns.push(restored.clone());
                            if writeback.source.mode == OperandMode::Move {
                                restored.retain(|place| *place != writeback.source.place);
                            }
                        }
                    }
                    Op::Cleanup(_, plan) => transferred.retain(|place| !matches!(place.root, Root::Local(root)
                        if program.cleanups[plan as usize].entries.iter().any(|drop| drop.slot == root))),
                    Op::MapLit(_, window, pairs, _) => transferred.retain(|place| !matches!(place.root, Root::Local(root) if in_range(root, window, pairs * 2))),
                    _ => {}
                }
                replacements.push((pc, body.unwind[pc], state.clone(), transferred, returns));
                step(program, body, pc, &classes, &mut state);
                OwnershipFlow::step(program, body, pc, &mut classes);
            }
        }
        for (pc, plan, state, transferred, returns) in replacements {
            let mut plan = decorate(program, plans, plan, &state);
            if let PlanKind::PendingCall { resume } = program.cleanups[plan as usize].kind {
                let resume = decorate(program, plans, resume, &transferred);
                let mut claim = program.cleanups[plan as usize].clone();
                claim.kind = PlanKind::PendingCall { resume };
                plan = if let Some(&existing) = plans.get(&claim) {
                    existing
                } else {
                    let next = program.cleanups.len() as u32;
                    program.cleanups.push(claim.clone());
                    plans.insert(claim, next);
                    next
                };
            }
            program.bodies[index].unwind[pc] = plan;
            if let Op::Call(_, _, _, _, table) = program.bodies[index].code[pc] {
                let mut writebacks = program.writebacks[table as usize].clone();
                for (writeback, state) in writebacks.iter_mut().zip(returns) {
                    writeback.return_plan = decorate(program, plans, writeback.return_plan, &state);
                }
                let table = program.intern_writebacks(writebacks);
                if let Op::Call(_, _, _, _, current) = &mut program.bodies[index].code[pc] {
                    *current = table;
                }
            }
        }
    }
}

#[cfg(test)]
mod oracle;

#[derive(Default)]
struct Flow {
    uses: Vec<Reg>,
    defs: Vec<Reg>,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn live_in(program: &Program, body: &Body) -> Vec<Vec<bool>> {
    let flows: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, op)| {
            let mut flow = flow(
                op,
                &program.paths,
                &program.captures,
                &program.cleanups,
                &program.writebacks,
            );
            for vacancy in &program.cleanups[body.unwind[pc] as usize].vacancies {
                use_root(&mut flow.uses, vacancy.root);
                use_path(&mut flow.uses, &program.paths[vacancy.path as usize]);
            }
            flow
        })
        .collect();
    solve_liveness(&body.code, &flows, body.registers as usize).0
}

fn strengthen_inout_seating(program: &mut Program) {
    let mut replacements = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        let borrowed: Vec<_> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(root),
                                ..
                            },
                        mode: OperandMode::Borrow,
                    },
                ) => Some(*root),
                _ => None,
            })
            .collect();
        let cleanup =
            plan_owned_registers(&program.cleanups, &program.writebacks, &program.paths, body);
        let flow = OwnershipFlow::new(program, body);
        flow.walk(program, body, |pc, classes| {
            let Op::Call(_, _, _, _, table) = body.code[pc] else {
                return;
            };
            let mut entries = program.writebacks[table as usize].clone();
            let mut changed = false;
            for entry in &mut entries {
                let Operand {
                    place:
                        Place {
                            root: Root::Local(root),
                            path,
                        },
                    mode: OperandMode::Copy,
                } = entry.source
                else {
                    continue;
                };
                if !program.paths[path as usize]
                    .iter()
                    .any(|proj| matches!(proj, Proj::Slice(_)))
                    && classes[root as usize] != OwnershipClass::Linear
                    && !body.cells.contains(&root)
                    && !borrowed.contains(&root)
                    && !cleanup.contains(&root)
                {
                    entry.source.mode = OperandMode::Move;
                    changed = true;
                }
            }
            if changed {
                replacements.push((body_index, pc, entries));
            }
        });
    }
    for (body, pc, entries) in replacements {
        #[cfg(debug_assertions)]
        if let Op::Call(_, _, _, _, before) = program.bodies[body].code[pc] {
            assert!(
                invariants::seating(&program.writebacks[before as usize], &entries),
                "inout seating relation"
            );
        }
        let table = program.intern_writebacks(entries);
        if let Op::Call(_, _, _, _, current) = &mut program.bodies[body].code[pc] {
            *current = table;
        }
    }
}

pub(crate) fn optimize(program: &mut Program) {
    strengthen_inout_seating(program);
    let borrowable: Vec<Vec<bool>> = program
        .bodies
        .iter()
        .map(|body| {
            body.params
                .iter()
                .map(|param| {
                    param.ownership != OwnershipClass::Linear
                        && param.mode == super::code::ParamMode::ByValue
                })
                .collect()
        })
        .collect();
    let fns = &program.fns;
    let dictionary_calls = &program.dictionary_calls;
    let paths = &program.paths;
    let captures = &program.captures;
    let cleanups = &program.cleanups;
    let writebacks = &program.writebacks;

    let load_classes: Vec<Vec<OwnershipClass>> = program
        .bodies
        .iter()
        .map(|body| {
            let classes = OwnershipFlow::new(program, body);
            let mut loads = vec![OwnershipClass::None; body.code.len()];
            classes.walk(program, body, |pc, state| {
                if let Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(owner),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) = body.code[pc]
                {
                    loads[pc] = state[owner as usize];
                }
            });
            loads
        })
        .collect();
    for (body, load_classes) in program.bodies.iter_mut().zip(&load_classes) {
        let unwound = plan_owned_registers(cleanups, writebacks, paths, body);
        let flows: Vec<Flow> = body
            .code
            .iter()
            .map(|op| flow(op, paths, captures, cleanups, writebacks))
            .collect();
        let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
        borrow_call_arguments(
            body,
            &flows,
            &live_out,
            writebacks,
            load_classes,
            (fns, dictionary_calls),
            &borrowable,
        );
        let cells = &body.cells;
        let cleanup_slots: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Cleanup(_, cleanup) => Some(&cleanups[*cleanup as usize].entries),
                _ => None,
            })
            .flatten()
            .map(|drop| drop.slot)
            .collect();
        // A borrowed root must keep its value while the borrow is live (a
        // callee's borrowed parameter reads it) so it never transfers.
        let borrowed_roots: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(slot),
                                path: _,
                            },
                        mode: OperandMode::Borrow,
                    },
                ) => Some(*slot),
                _ => None,
            })
            .collect();

        let mut borrowed_values = vec![false; body.registers as usize];
        let mut transfers = vec![Vec::new(); body.registers as usize];
        let mut pending_borrows = Vec::new();
        for op in &body.code {
            match *op {
                Op::Load(
                    dst,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    },
                ) => pending_borrows.push(dst),
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        ..
                    },
                )
                | Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                )
                | Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => transfers[src as usize].push(dst),
                _ => {}
            }
        }
        while let Some(reg) = pending_borrows.pop() {
            if std::mem::replace(&mut borrowed_values[reg as usize], true) {
                continue;
            }
            pending_borrows.extend_from_slice(&transfers[reg as usize]);
        }
        let params = body.param_count();
        for (pc, op) in body.code.iter_mut().enumerate() {
            #[cfg(debug_assertions)]
            let before = *op;
            let live = &live_out[pc];
            *op = match *op {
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
                ) if !live[src as usize] => Op::Assign(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(slot),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[slot as usize]
                    && slot >= params
                    && !cells.contains(&slot)
                    && !cleanup_slots.contains(&slot)
                    && !unwound.contains(&slot)
                    && !borrowed_roots.contains(&slot) =>
                {
                    Op::Load(
                        dst,
                        Operand {
                            place: Place {
                                root: Root::Local(slot),
                                path: 0,
                            },
                            mode: OperandMode::Move,
                        },
                    )
                }
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if path != 0
                    && src >= params
                    && !borrowed_values[src as usize]
                    && !live[src as usize]
                    && !cells.contains(&src)
                    && !cleanup_slots.contains(&src)
                    && !unwound.contains(&src)
                    && !borrowed_roots.contains(&src) =>
                {
                    Op::Load(
                        dst,
                        Operand {
                            place: Place {
                                root: Root::Local(src),
                                path,
                            },
                            mode: OperandMode::Move,
                        },
                    )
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
                ) if !live[src as usize] && root_local(root) != Some(src) => Op::Store(
                    Place { root, path: 0 },
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::WritePath(
                    Place { root, path },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] => Op::WritePath(
                    Place { root, path },
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                Op::Some(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) if !live[src as usize] => Op::Some(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                        mode: OperandMode::Move,
                    },
                ),
                other => other,
            };
            #[cfg(debug_assertions)]
            assert!(
                invariants::rewrite(before, *op),
                "ownership strengthening relation"
            );
        }

        // The rewrites preserve liveness: a moving load's added definition is also a use.
        borrow_projection_bases(body, paths, captures, cleanups, writebacks, &live_out);
        insert_releases(body, paths, captures, cleanups, writebacks, &unwound);
    }
}

/// The registers a body's plans own: the entries and retiring argument of
/// every instruction's plan, of each pending-call plan's resume plan, and of
/// each writeback's return plan. A trapping instruction hands them to its
/// plan, so they stay in use however dead normal flow makes them look.
fn plan_owned_registers(
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    paths: &[Vec<Proj>],
    body: &Body,
) -> Vec<Reg> {
    let resumes = body.unwind.iter().map(|&plan| resume_plan(cleanups, plan));
    let returns = body
        .code
        .iter()
        .filter_map(|op| match *op {
            Op::Call(_, _, _, _, table) => Some(table),
            _ => None,
        })
        .flat_map(|table| {
            writebacks[table as usize]
                .iter()
                .map(|entry| entry.return_plan)
        });
    let mut owned: Vec<Reg> = body
        .unwind
        .iter()
        .copied()
        .chain(resumes)
        .chain(returns)
        .flat_map(|plan| {
            let plan = &cleanups[plan as usize];
            let mut regs: Vec<_> = plan.entries.iter().map(|drop| drop.slot).collect();
            regs.extend(plan.retiring);
            for vacancy in &plan.vacancies {
                use_root(&mut regs, vacancy.root);
                use_path(&mut regs, &paths[vacancy.path as usize]);
            }
            regs
        })
        .collect();
    owned.sort_unstable();
    owned.dedup();
    owned
}

fn borrow_call_arguments(
    body: &mut Body,
    flows: &[Flow],
    live_out: &[Vec<bool>],
    writebacks: &[Vec<Writeback>],
    load_classes: &[OwnershipClass],
    named_calls: (&[super::code::BodyId], &[super::code::DictionaryCallDecl]),
    borrowable: &[Vec<bool>],
) {
    let (fns, dictionary_calls) = named_calls;
    let entries = branch_entries(&body.code);
    for (load, class) in load_classes.iter().enumerate().take(body.code.len()) {
        let Op::Load(
            mut value,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[load]
        else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) || *class == OwnershipClass::Linear {
            continue;
        }
        for pc in load + 1..body.code.len() {
            let op = body.code[pc];
            let flow = &flows[pc];
            if entries[pc]
                || flow.defs.contains(&owner)
                || (flow.uses.contains(&owner)
                    && !matches!(
                        op,
                        Op::Load(
                            _,
                            Operand {
                                place: Place {
                                    root: Root::Local(_),
                                    path: 0
                                },
                                mode: OperandMode::Copy | OperandMode::Borrow
                            }
                        )
                    ))
            {
                break;
            }
            if let Op::Call(
                _,
                target @ (Callee::Fn(_) | Callee::Dictionary(_)),
                start,
                count,
                plan,
            ) = op
            {
                let (callee, erased_borrowable) = match target {
                    Callee::Fn(id) => (id, true),
                    Callee::Dictionary(index) => {
                        let declaration = &dictionary_calls[index as usize];
                        let compatible = in_range(value, start, count)
                            && declaration.params[(value - start) as usize].ownership
                                != OwnershipClass::Linear;
                        (declaration.function, compatible)
                    }
                    _ => unreachable!("a named call target"),
                };
                if erased_borrowable
                    && in_range(value, start, count)
                    && borrowable[fns[callee.0 as usize].0 as usize][(value - start) as usize]
                    && !in_range(owner, start, count)
                    && !live_out[pc][value as usize]
                    && !writebacks[plan as usize]
                        .iter()
                        .any(|writeback| start + writeback.param == value)
                {
                    let Op::Load(
                        dst,
                        Operand {
                            place: Place { root, path: 0 },
                            mode: OperandMode::Copy,
                        },
                    ) = body.code[load]
                    else {
                        unreachable!()
                    };
                    body.code[load] = Op::Load(
                        dst,
                        Operand {
                            place: Place { root, path: 0 },
                            mode: OperandMode::Borrow,
                        },
                    );
                    #[cfg(debug_assertions)]
                    assert!(
                        invariants::rewrite(
                            Op::Load(
                                dst,
                                Operand {
                                    place: Place { root, path: 0 },
                                    mode: OperandMode::Copy
                                }
                            ),
                            body.code[load]
                        ),
                        "argument borrowing relation"
                    );
                }
                break;
            }
            if matches!(
                op,
                Op::Jump(_)
                    | Op::JumpIfFalse(..)
                    | Op::JumpIfTrue(..)
                    | Op::JumpIfIntGe(..)
                    | Op::IncrementInt(..)
                    | Op::Return(_)
                    | Op::Panic(_)
                    | Op::Unreachable
                    | Op::Call(..)
                    | Op::CallDefault(..)
                    | Op::ConstRef(..)
                    | Op::Spawn(..)
                    | Op::ScopeEnter
                    | Op::ScopeExit
                    | Op::Cleanup(..)
            ) {
                break;
            }
            if flow.uses.contains(&value) {
                match op {
                    Op::Assign(
                        dst,
                        Operand {
                            place:
                                Place {
                                    root: Root::Local(src),
                                    path: 0,
                                },
                            mode: OperandMode::Copy | OperandMode::Move,
                        },
                    ) if src == value
                        && !live_out[pc][value as usize]
                        && !body.cells.contains(&dst) =>
                    {
                        value = dst;
                    }
                    _ => break,
                }
            } else if flow.defs.contains(&value) {
                break;
            }
        }
    }
}

fn branch_entries(code: &[Op]) -> Vec<bool> {
    let mut entries = vec![false; code.len() + 1];
    for &op in code {
        match op {
            Op::Jump(target)
            | Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target)
            | Op::IncrementInt(_, target) => entries[target as usize] = true,
            _ => {}
        }
    }
    entries
}

fn borrow_projection_bases(
    body: &mut Body,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    live_out: &[Vec<bool>],
) {
    let flows: Vec<Flow> = body
        .code
        .iter()
        .map(|op| flow(op, paths, captures, cleanups, writebacks))
        .collect();
    let entries = branch_entries(&body.code);
    for load in 0..body.code.len() {
        let Op::Load(
            value,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) = body.code[load]
        else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) {
            continue;
        }
        for (consumer, flow) in flows.iter().enumerate().skip(load + 1) {
            if matches!(
                body.code[consumer],
                Op::Jump(_)
                    | Op::JumpIfFalse(_, _)
                    | Op::JumpIfTrue(_, _)
                    | Op::JumpIfIntGe(_, _, _)
                    | Op::IncrementInt(_, _)
                    | Op::Return(_)
            ) || entries[consumer]
                || flow.defs.contains(&owner)
                || flow.defs.contains(&value)
                || consumes(body.code[consumer], owner, captures)
                || matches!(body.code[consumer], Op::IterElem(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _) if src == owner)
                || matches!(body.code[consumer], Op::Cleanup(_, plan)
                    if cleanups[plan as usize].entries.iter().any(|drop| drop.slot == owner))
            {
                break;
            }
            if !flow.uses.contains(&value) {
                continue;
            }
            if !live_out[consumer][value as usize]
                && matches!(
                    body.code[consumer],
                    Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: _ }, mode: OperandMode::Copy | OperandMode::Move })
                        if src == value
                )
            {
                #[cfg(debug_assertions)]
                let before = body.code[load];
                body.code[load] = Op::Load(
                    value,
                    Operand {
                        place: Place {
                            root: Root::Local(owner),
                            path: 0,
                        },
                        mode: OperandMode::Borrow,
                    },
                );
                #[cfg(debug_assertions)]
                assert!(
                    invariants::rewrite(before, body.code[load]),
                    "projection borrowing relation"
                );
            }
            break;
        }
    }
}

fn insert_releases(
    body: &mut Body,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
    unwound: &[Reg],
) {
    if body.code.is_empty() {
        return;
    }
    let flows: Vec<Flow> = body
        .code
        .iter()
        .map(|op| flow(op, paths, captures, cleanups, writebacks))
        .collect();
    let (live_in, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    let mut pinned = vec![false; body.registers as usize];
    for reg in 0..body.param_count() {
        pinned[reg as usize] = true;
    }
    for &reg in &body.cells {
        pinned[reg as usize] = true;
    }
    for (reg, &scalar) in body.scalar.iter().enumerate() {
        if scalar {
            pinned[reg] = true;
        }
    }
    for op in &body.code {
        if let Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(reg),
                        path: _,
                    },
                mode: OperandMode::Borrow,
            },
        ) = *op
        {
            pinned[reg as usize] = true;
        }
    }
    for &reg in unwound {
        pinned[reg as usize] = true;
    }

    let mut after = vec![Vec::new(); body.code.len()];
    let mut target_edges = vec![Vec::new(); body.code.len()];
    for pc in 0..body.code.len() {
        match body.code[pc] {
            Op::JumpIfFalse(condition, target) | Op::JumpIfTrue(condition, target) => {
                after[pc] = edge_releases(
                    &[condition],
                    &live_out[pc],
                    live_in.get(pc + 1).map(Vec::as_slice),
                    &pinned,
                );
                target_edges[pc] = edge_releases(
                    &[condition],
                    &live_out[pc],
                    live_in.get(target as usize).map(Vec::as_slice),
                    &pinned,
                );
            }
            Op::JumpIfIntGe(a, b, target) => {
                after[pc] = edge_releases(
                    &[a, b],
                    &live_out[pc],
                    live_in.get(pc + 1).map(Vec::as_slice),
                    &pinned,
                );
                target_edges[pc] = edge_releases(
                    &[a, b],
                    &live_out[pc],
                    live_in.get(target as usize).map(Vec::as_slice),
                    &pinned,
                );
            }
            Op::Jump(_)
            | Op::IncrementInt(_, _)
            | Op::Return(_)
            | Op::Panic(_)
            | Op::Unreachable
            | Op::Release(_)
            | Op::Cleanup(..) => {}
            _ => {
                for &reg in &flows[pc].uses {
                    if !live_out[pc][reg as usize]
                        && !pinned[reg as usize]
                        && !flows[pc].defs.contains(&reg)
                        && !consumes(body.code[pc], reg, captures)
                        && !after[pc].contains(&reg)
                    {
                        after[pc].push(reg);
                    }
                }
                for &reg in &flows[pc].defs {
                    if !live_out[pc][reg as usize]
                        && !pinned[reg as usize]
                        && !clears(body.code[pc], reg)
                        && !after[pc].contains(&reg)
                    {
                        after[pc].push(reg);
                    }
                }
            }
        }
    }

    if let Some(tail) = after.last_mut() {
        tail.clear();
    }

    let mut mapping = vec![0_u32; body.code.len()];
    let mut next = 0_u32;
    for pc in 0..body.code.len() {
        mapping[pc] = next;
        next += 1 + after[pc].len() as u32;
    }
    let mut edge_at = vec![None; body.code.len()];
    for pc in 0..body.code.len() {
        if !target_edges[pc].is_empty() {
            edge_at[pc] = Some(next);
            next += target_edges[pc].len() as u32 + 1;
        }
    }
    let end = next;

    let old_failures = body
        .failure_metadata
        .as_mut()
        .map(|metadata| std::mem::take(&mut metadata.instructions));
    let old_code = std::mem::take(&mut body.code);
    let old_spans = std::mem::take(&mut body.spans);
    let old_scalar_results = std::mem::take(&mut body.scalar_results);
    let old_result_ownership = std::mem::take(&mut body.result_ownership);
    let old_unwind = std::mem::take(&mut body.unwind);
    debug_assert_eq!(old_code.len(), old_spans.len());
    debug_assert_eq!(old_code.len(), old_scalar_results.len());
    debug_assert_eq!(old_code.len(), old_unwind.len());
    let inserted_plan = |before: usize| old_unwind[before];
    body.code.reserve(end as usize);
    body.spans.reserve(end as usize);
    body.scalar_results.reserve(end as usize);
    body.unwind.reserve(end as usize);
    for (pc, (op, span)) in old_code
        .iter()
        .copied()
        .zip(old_spans.iter().copied())
        .enumerate()
    {
        body.code.push(remap_op(op, &mapping, edge_at[pc], end));
        if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
            metadata.instructions.push(original[pc].clone());
        }
        body.spans.push(span);
        body.scalar_results.push(old_scalar_results[pc]);
        body.result_ownership.push(old_result_ownership[pc]);
        body.unwind.push(old_unwind[pc]);
        for &reg in &after[pc] {
            let plan = inserted_plan(pc + 1);
            body.code.push(Op::Release(reg));
            if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
                let probes = metadata.continuation(&original[pc + 1]);
                metadata.instructions.push(probes);
            }

            body.spans.push(span);
            body.scalar_results.push(None);
            body.result_ownership
                .push(crate::vm::code::OwnershipClass::None);
            body.unwind.push(plan);
        }
    }
    for pc in 0..old_code.len() {
        if target_edges[pc].is_empty() {
            continue;
        }
        let span = old_spans[pc];
        let target = match old_code[pc] {
            Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target) => target,
            _ => unreachable!("only a conditional has a split target edge"),
        };
        let plan = inserted_plan(target as usize);
        for &reg in &target_edges[pc] {
            body.code.push(Op::Release(reg));
            if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
                let probes = metadata.continuation(&original[target as usize]);
                metadata.instructions.push(probes);
            }

            body.spans.push(span);
            body.scalar_results.push(None);
            body.result_ownership
                .push(crate::vm::code::OwnershipClass::None);
            body.unwind.push(plan);
        }
        body.code
            .push(Op::Jump(remap_target(target, &mapping, end)));
        if let (Some(metadata), Some(original)) = (&mut body.failure_metadata, &old_failures) {
            let probes = metadata.continuation(&original[target as usize]);
            metadata.instructions.push(probes);
        }

        body.spans.push(span);
        body.scalar_results.push(None);
        body.result_ownership
            .push(crate::vm::code::OwnershipClass::None);
        body.unwind.push(plan);
    }
    for pc in &mut body.copy_calls {
        *pc = mapping[*pc as usize];
    }
    debug_assert_eq!(body.code.len(), body.spans.len());
    debug_assert_eq!(body.code.len(), body.scalar_results.len());
    debug_assert_eq!(body.code.len(), body.unwind.len());
    debug_assert_eq!(body.code.len(), end as usize);
    #[cfg(debug_assertions)]
    assert!(
        invariants::insertion(
            body,
            invariants::BeforeInsertion {
                code: &old_code,
                spans: &old_spans,
                scalars: &old_scalar_results,
                ownership: &old_result_ownership,
                unwind: &old_unwind,
                probes: old_failures.as_deref()
            },
            &mapping
        ),
        "release insertion relation"
    );
}

fn edge_releases(
    conditions: &[Reg],
    live_out: &[bool],
    successor: Option<&[bool]>,
    pinned: &[bool],
) -> Vec<Reg> {
    let mut releases = Vec::new();
    for reg in 0..live_out.len() {
        let needed = successor.is_some_and(|live| live[reg]);
        if (live_out[reg] || conditions.contains(&(reg as Reg))) && !needed && !pinned[reg] {
            releases.push(reg as Reg);
        }
    }
    releases
}

fn consumes(op: Op, reg: Reg, captures: &[Vec<CaptureSrc>]) -> bool {
    match op {
        Op::Assign(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Store(Place { root: _, path: 0 }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::WritePath(Place { root: _, path: _ }, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })

        | Op::Some(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }) => src == reg,
        Op::Load(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move })
        | Op::Decompose(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _) => src == reg,
        Op::List(_, start, count) | Op::Tuple(_, start, count) => in_range(reg, start, count),
        Op::MapLit(_, start, count, _) => in_range(reg, start, count * 2),
        Op::Closure(_, _, capture) => captures[capture as usize]
            .iter()
            .any(|source| matches!(source, CaptureSrc::Snapshot(Operand { place: Place { root: Root::Local(source), path: 0 }, mode: OperandMode::Move }) if *source == reg)),
        Op::Call(_, _, start, count, _) => in_range(reg, start, count),
        Op::Spawn(_, src) => src == reg,
        _ => false,
    }
}

fn clears(op: Op, reg: Reg) -> bool {
    match op {
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => src == reg && dst != reg,
        Op::Release(cleared) => cleared == reg,
        _ => false,
    }
}

fn in_range(reg: Reg, start: Reg, count: u32) -> bool {
    reg >= start && reg < start + count
}

fn remap_op(op: Op, mapping: &[u32], edge: Option<u32>, end: u32) -> Op {
    match op {
        Op::Jump(target) => Op::Jump(remap_target(target, mapping, end)),
        Op::JumpIfFalse(reg, target) => Op::JumpIfFalse(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfTrue(reg, target) => Op::JumpIfTrue(
            reg,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::JumpIfIntGe(a, b, target) => Op::JumpIfIntGe(
            a,
            b,
            edge.unwrap_or_else(|| remap_target(target, mapping, end)),
        ),
        Op::IncrementInt(reg, target) => Op::IncrementInt(reg, remap_target(target, mapping, end)),
        other => {
            debug_assert!(edge.is_none(), "only a conditional has a split target edge");
            other
        }
    }
}

fn remap_target(target: u32, mapping: &[u32], end: u32) -> u32 {
    if target as usize == mapping.len() {
        end
    } else {
        mapping[target as usize]
    }
}

fn solve_liveness(
    code: &[Op],
    flows: &[Flow],
    registers: usize,
) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
    let mut live_in = vec![vec![false; registers]; code.len()];
    let mut live_out = live_in.clone();

    loop {
        let mut changed = false;
        for pc in (0..code.len()).rev() {
            let mut out = vec![false; registers];
            for successor in successors(code, pc) {
                if successor < code.len() {
                    union(&mut out, &live_in[successor]);
                }
            }

            let mut input = out.clone();
            for &reg in &flows[pc].defs {
                input[reg as usize] = false;
            }
            for &reg in &flows[pc].uses {
                input[reg as usize] = true;
            }

            if live_out[pc] != out {
                live_out[pc] = out;
                changed = true;
            }
            if live_in[pc] != input {
                live_in[pc] = input;
                changed = true;
            }
        }
        if !changed {
            return (live_in, live_out);
        }
    }
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

fn successors(code: &[Op], pc: usize) -> Vec<usize> {
    match code[pc] {
        Op::Jump(target) | Op::IncrementInt(_, target) => vec![target as usize],
        Op::JumpIfFalse(_, target) | Op::JumpIfTrue(_, target) | Op::JumpIfIntGe(_, _, target) => {
            vec![pc + 1, target as usize]
        }
        Op::Return(_) | Op::Panic(_) | Op::Unreachable => Vec::new(),
        _ => vec![pc + 1],
    }
}

fn flow(
    op: &Op,
    paths: &[Vec<Proj>],
    captures: &[Vec<CaptureSrc>],
    cleanups: &[CleanupPlan],
    writebacks: &[Vec<Writeback>],
) -> Flow {
    let mut flow = Flow::default();
    let mut use_reg = |reg| push_once(&mut flow.uses, reg);
    let mut def_reg = |reg| push_once(&mut flow.defs, reg);

    match *op {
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
        | Op::ConstRef(dst, _)
        | Op::Set(dst)
        | Op::Deque(dst)
        | Op::None(dst)
        | Op::CallDefault(dst, _) => def_reg(dst),

        Op::Release(reg) => {
            use_reg(reg);
            def_reg(reg);
        }

        Op::Decompose(
            dst,
            Operand {
                place: Place { root, path: 0 },
                ..
            },
            _,
        ) => {
            use_root(&mut flow.uses, root);
            def_root(&mut flow.defs, root);
            push_once(&mut flow.defs, dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path },
                ..
            },
        ) if path != 0 => {
            if let Root::Local(src) = root {
                use_reg(src);
            }
            use_path(&mut flow.uses, &paths[path as usize]);
            def_reg(dst);
        }

        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::NegInt(dst, src)
        | Op::NegFloat(dst, src)
        | Op::NumericUnary(dst, src, _)
        | Op::Not(dst, src)
        | Op::Format(dst, src, _)
        | Op::Some(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        )
        | Op::IterLen(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }

        // The cursor is read and written in place, so it is a use as well as
        // a definition.
        Op::IterAdvance(dst, src) => {
            use_reg(src);
            use_reg(dst);
            def_reg(dst);
        }

        Op::Load(
            dst,
            Operand {
                place: Place { root, path: 0 },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) => {
            use_root(&mut flow.uses, root);
            if matches!(
                op,
                Op::Load(
                    _,
                    Operand {
                        place: Place { root: _, path: 0 },
                        mode: OperandMode::Move
                    }
                )
            ) && let Some(reg) = root_local(root)
            {
                def_reg(reg);
            }
            def_reg(dst);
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
            use_reg(src);
            def_root(&mut flow.defs, root);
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
            use_reg(a);
            use_reg(b);
            def_reg(dst);
        }

        Op::AddIntImm(dst, src, _)
        | Op::SubIntImm(dst, src, _)
        | Op::MulIntImm(dst, src, _)
        | Op::DivIntImm(dst, src, _)
        | Op::RemIntImm(dst, src, _) => {
            use_reg(src);
            def_reg(dst);
        }

        Op::Jump(_) | Op::ScopeEnter | Op::ScopeExit | Op::Unreachable => {}
        Op::IncrementInt(reg, _) => {
            use_reg(reg);
            def_reg(reg);
        }
        Op::JumpIfIntGe(a, b, _) => {
            use_reg(a);
            use_reg(b);
        }
        Op::JumpIfFalse(reg, _) | Op::JumpIfTrue(reg, _) | Op::Return(reg) | Op::Panic(reg) => {
            use_reg(reg);
        }
        Op::Cleanup(reg, cleanup) => {
            def_reg(reg);
            for drop in &cleanups[cleanup as usize].entries {
                use_reg(drop.slot);
            }
        }

        Op::List(dst, start, count) | Op::Tuple(dst, start, count) => {
            for reg in start..start + count {
                use_reg(reg);
            }
            def_reg(dst);
        }
        Op::MapLit(dst, start, count, _) => {
            use_range(&mut flow.uses, start, count * 2);
            def_reg(dst);
        }
        Op::Concat(dst, start, count) => {
            use_range(&mut flow.uses, start, count);
            def_reg(dst);
        }
        Op::Closure(dst, _, capture) => {
            for source in &captures[capture as usize] {
                match source {
                    CaptureSrc::Shared(Root::Local(reg))
                    | CaptureSrc::Boxed(Root::Local(reg))
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    })
                    | CaptureSrc::Snapshot(Operand {
                        place:
                            Place {
                                root: Root::Local(reg),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    }) => use_reg(*reg),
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
            def_reg(dst);
        }

        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => {
            use_reg(src);
            use_path(&mut flow.uses, &paths[path as usize]);
            def_reg(dst);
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
            if let Some(reg) = root_local(root) {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(src);
            def_root(&mut flow.defs, root);
        }
        Op::TupleWrite(root, path, source, source_path, _) => {
            if !paths[path as usize].is_empty()
                && let Some(reg) = root_local(root)
            {
                use_reg(reg);
            }
            for proj in &paths[path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            use_reg(source);
            for proj in &paths[source_path as usize] {
                match proj {
                    Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                    Proj::Field(_) => {}
                }
            }
            if let Some(reg) = root_local(root) {
                def_reg(reg);
            }
            def_reg(source);
        }
        Op::CheckPlace(root, path) => {
            use_root(&mut flow.uses, root);
            use_path(&mut flow.uses, &paths[path as usize]);
        }

        Op::Call(dst, callee, start, count, writeback) => {
            if let Callee::Value(reg) = callee {
                use_reg(reg);
            }
            let writebacks = &writebacks[writeback as usize];
            for param in 0..count {
                if !writebacks.iter().any(|writeback| writeback.param == param) {
                    use_reg(start + param);
                }
            }
            for writeback in writebacks {
                if let Some(reg) = root_local(writeback.source.place.root) {
                    use_reg(reg);
                    def_reg(reg);
                }
                for proj in &paths[writeback.source.place.path as usize] {
                    match proj {
                        Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => use_reg(*reg),
                        Proj::Field(_) => {}
                    }
                }
            }
            def_reg(dst);
        }

        Op::IsVariant(dst, src, _, _) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
            at,
        ) => {
            use_reg(src);
            use_reg(at);
            def_reg(dst);
        }
        Op::Spawn(dst, src) => {
            use_reg(src);
            def_reg(dst);
        }
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::WritePath(..)
        | Op::Decompose(..)
        | Op::ReadPath(..)
        | Op::Some(..)
        | Op::IterElem(..) => unreachable!("verified operand domain"),
    }
    flow
}

fn push_once(registers: &mut Vec<Reg>, reg: Reg) {
    if !registers.contains(&reg) {
        registers.push(reg);
    }
}

fn use_range(registers: &mut Vec<Reg>, start: Reg, count: u32) {
    for reg in start..start + count {
        push_once(registers, reg);
    }
}

fn use_path(registers: &mut Vec<Reg>, path: &[Proj]) {
    for proj in path {
        match proj {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => push_once(registers, *reg),
            Proj::Field(_) => {}
        }
    }
}

fn use_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

fn def_root(registers: &mut Vec<Reg>, root: Root) {
    if let Some(reg) = root_local(root) {
        push_once(registers, reg);
    }
}

fn root_local(root: Root) -> Option<Reg> {
    match root {
        Root::Local(reg) => Some(reg),
        Root::Capture(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::ModuleId;
    use crate::span::Span;
    use crate::vm::code::Body;

    fn body(registers: u32, code: Vec<Op>) -> Body {
        Body {
            failure_metadata: None,
            name: "f".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers,
            scalar: vec![false; registers as usize],
            scalar_types: vec![None; registers as usize],
            scalar_results: vec![None; code.len()],
            result_ownership: code
                .iter()
                .map(|op| {
                    if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                        crate::vm::code::OwnershipClass::Counted
                    } else {
                        crate::vm::code::OwnershipClass::None
                    }
                })
                .collect(),
            result_scalar: None,

            unwind: vec![0; code.len()],
            reuse_capacity: code.len() as u32,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }
    }

    #[test]
    fn copy_inout_strengthening_uses_unobserved_non_linear_roots() {
        use crate::vm::code::{ParamDecl, ParamMode};
        for (path, class, cell, expected) in [
            (0, OwnershipClass::Counted, false, OperandMode::Move),
            (1, OwnershipClass::Counted, false, OperandMode::Move),
            (2, OwnershipClass::Counted, false, OperandMode::Move),
            (3, OwnershipClass::Counted, false, OperandMode::Move),
            (4, OwnershipClass::Counted, false, OperandMode::Copy),
            (1, OwnershipClass::Linear, false, OperandMode::Copy),
            (1, OwnershipClass::Counted, true, OperandMode::Copy),
        ] {
            let mut b = body(
                3,
                vec![Op::Call(2, Callee::Value(1), 2, 0, 0), Op::Return(2)],
            );
            b.params.push(ParamDecl {
                mode: ParamMode::ByValue,
                ownership: class,
            });
            if cell {
                b.cells.push(0);
            }
            let mut program = Program {
                bodies: vec![b],
                paths: vec![
                    vec![],
                    vec![Proj::Field(0)],
                    vec![Proj::Index(1)],
                    vec![Proj::Key(1)],
                    vec![Proj::Slice(1)],
                ],
                ..Program::default()
            };
            program.writebacks[0] = vec![Writeback {
                param: 0,
                source: Operand {
                    place: Place {
                        root: Root::Local(0),
                        path,
                    },
                    mode: OperandMode::Copy,
                },
                ownership: OwnershipClass::Counted,
                span: Span::new(0, 0),
                return_plan: 0,
            }];
            strengthen_inout_seating(&mut program);
            let Op::Call(_, _, _, _, table) = program.bodies[0].code[0] else {
                unreachable!()
            };
            assert_eq!(program.writebacks[table as usize][0].source.mode, expected);
        }
    }

    #[test]
    fn vacancy_claims_follow_cleanup_transfer_and_call_delivery_prefixes() {
        use crate::vm::code::{BodyId, CleanupDrop, ParamDecl, ParamMode};
        let selected = Place {
            root: Root::Local(0),
            path: 1,
        };
        for call in [false, true] {
            let code = if call {
                vec![Op::Call(2, Callee::Value(3), 4, 0, 1), Op::Return(2)]
            } else {
                vec![
                    Op::Load(
                        2,
                        Operand {
                            place: selected,
                            mode: OperandMode::Move,
                        },
                    ),
                    Op::Unit(3),
                    Op::Cleanup(3, 1),
                    Op::Return(3),
                ]
            };
            let mut b = body(5, code);
            b.params = vec![
                ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: OwnershipClass::Linear,
                },
                ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: OwnershipClass::None,
                },
            ];
            b.result_ownership.fill(OwnershipClass::None);
            if !call {
                b.result_ownership[0] = OwnershipClass::Linear;
            }
            let mut program = Program {
                bodies: vec![b],
                paths: vec![Vec::new(), vec![Proj::Index(1)]],
                ..Program::default()
            };
            program.cleanups.push(CleanupPlan {
                retiring: None,
                entries: vec![CleanupDrop {
                    slot: 0,
                    moved: Vec::new(),
                }],
                kind: PlanKind::Scope,
                vacancies: Vec::new(),
            });
            if call {
                program.writebacks.push(vec![Writeback {
                    param: 0,
                    source: Operand {
                        place: selected,
                        mode: OperandMode::Move,
                    },
                    ownership: OwnershipClass::Linear,
                    span: Span::new(0, 0),
                    return_plan: 1,
                }]);
            }
            let mut plans = std::collections::HashMap::new();
            annotate_disposition(&mut program, BodyId(0), &[], &mut plans);
            annotate_vacancies(&mut program, &mut plans);
            let pc = if call { 0 } else { 2 };
            let active = &program.cleanups[program.bodies[0].unwind[pc] as usize];
            let PlanKind::PendingCall { resume } = active.kind else {
                panic!("ownership handoff")
            };
            let resume = &program.cleanups[resume as usize];
            if call {
                assert!(active.vacancies.is_empty());
                assert_eq!(resume.vacancies, [selected]);
                let Op::Call(_, _, _, _, table) = program.bodies[0].code[0] else {
                    unreachable!()
                };
                assert_eq!(
                    program.cleanups[program.writebacks[table as usize][0].return_plan as usize]
                        .vacancies,
                    [selected]
                );
                assert!(
                    program.cleanups[program.bodies[0].unwind[1] as usize]
                        .vacancies
                        .is_empty()
                );
            } else {
                assert_eq!(active.vacancies, [selected]);
                assert!(resume.vacancies.is_empty());
            }
        }
    }

    #[test]
    fn cleanup_callback_scratch_is_not_live_on_an_alternative_edge() {
        let mut b = body(
            4,
            vec![
                Op::Bool(0, true),
                Op::JumpIfFalse(0, 4),
                Op::Cleanup(1, 1),
                Op::Jump(6),
                Op::Str(1, 0),
                Op::Panic(1),
                Op::Unit(2),
                Op::Return(2),
            ],
        );
        b.scalar[0] = true;
        let mut program = Program {
            bodies: vec![b],
            strings: vec!["unreachable".into()],
            cleanups: vec![CleanupPlan::EMPTY_SCOPE, CleanupPlan::EMPTY_SCOPE],
            ..Program::default()
        };
        optimize(&mut program);
        assert!(!program.bodies[0].code.contains(&Op::Release(1)));
    }

    #[test]
    fn a_tail_without_an_original_continuation_has_no_inserted_release() {
        let code = vec![Op::Str(0, 0), Op::Format(1, 0, 0)];
        let mut program = Program {
            bodies: vec![body(2, code.clone())],
            ..Program::default()
        };
        optimize(&mut program);
        assert_eq!(program.bodies[0].code, code);
    }

    #[test]
    fn cleanup_callback_scratch_is_not_an_owner_to_release() {
        let mut b = body(3, vec![Op::Cleanup(1, 1), Op::Unit(2), Op::Return(2)]);
        b.params.push(crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: OwnershipClass::Linear,
        });
        b.result_ownership.fill(OwnershipClass::None);
        let mut program = Program {
            bodies: vec![b],
            ..Program::default()
        };
        program.cleanups.push(CleanupPlan {
            retiring: None,
            entries: vec![super::super::code::CleanupDrop {
                slot: 0,
                moved: Vec::new(),
            }],
            vacancies: Vec::new(),
            kind: PlanKind::Scope,
        });
        optimize(&mut program);
        assert!(!program.bodies[0].code.contains(&Op::Release(1)));
    }

    #[test]
    fn ownership_flow_keeps_only_block_entries_and_replays_moves_and_cleanup() {
        let mut b = body(
            3,
            vec![
                Op::Assign(1, Operand::local(0, OperandMode::Move)),
                Op::Unit(2),
                Op::Cleanup(2, 1),
                Op::Return(2),
            ],
        );
        b.params.push(crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: OwnershipClass::Linear,
        });
        b.result_ownership = vec![
            OwnershipClass::Linear,
            OwnershipClass::None,
            OwnershipClass::None,
            OwnershipClass::None,
        ];
        let mut program = Program {
            bodies: vec![b],
            ..Program::default()
        };
        program.cleanups.push(CleanupPlan {
            retiring: None,
            vacancies: Vec::new(),
            entries: vec![super::super::code::CleanupDrop {
                slot: 1,
                moved: Vec::new(),
            }],
            kind: PlanKind::Scope,
        });
        let body = &program.bodies[0];
        let flow = OwnershipFlow::new(&program, body);
        assert_eq!(flow.entries.len(), 1);
        assert_eq!(
            flow.state_before(&program, body, 0),
            [
                OwnershipClass::Linear,
                OwnershipClass::None,
                OwnershipClass::None
            ]
        );
        assert_eq!(
            flow.state_before(&program, body, 1),
            [
                OwnershipClass::None,
                OwnershipClass::Linear,
                OwnershipClass::None
            ]
        );
        assert_eq!(
            flow.state_before(&program, body, 3),
            [OwnershipClass::None; 3]
        );
    }

    #[test]
    fn ownership_flow_joins_linear_classes_and_reaches_loop_fixed_point() {
        let mut b = body(
            3,
            vec![
                Op::JumpIfFalse(0, 3),
                Op::Assign(2, Operand::local(1, OperandMode::Copy)),
                Op::Jump(4),
                Op::Unit(2),
                Op::JumpIfFalse(0, 1),
                Op::Return(0),
            ],
        );
        b.params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: OwnershipClass::None,
            },
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: OwnershipClass::Linear,
            },
        ];
        b.result_ownership = vec![
            OwnershipClass::None,
            OwnershipClass::Linear,
            OwnershipClass::None,
            OwnershipClass::None,
            OwnershipClass::None,
            OwnershipClass::None,
        ];
        let program = Program {
            bodies: vec![b],
            ..Program::default()
        };
        let body = &program.bodies[0];
        let flow = OwnershipFlow::new(&program, body);
        assert_eq!(
            flow.state_before(&program, body, 4)[2],
            OwnershipClass::Linear
        );
        let mut visited = Vec::new();
        flow.walk(&program, body, |pc, classes| {
            visited.push((pc, classes.to_vec()))
        });
        assert_eq!(visited.len(), body.code.len());
        for (pc, classes) in visited {
            assert_eq!(classes, flow.state_before(&program, body, pc));
        }
    }

    #[test]
    fn only_the_last_use_moves() {
        let mut program = Program {
            bodies: vec![body(
                3,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Assign(
                        2,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Return(2),
                ],
            )],
            ..Program::default()
        };
        optimize(&mut program);

        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place { root: _, path: 0 },
                    mode: OperandMode::Move
                }
            )
        ));
        assert!(matches!(
            program.bodies[0].code[1],
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0
                    },
                    mode: OperandMode::Move
                }
            )
        ));
    }

    #[test]
    fn an_existing_release_remains_the_only_disposal() {
        let mut program = Program {
            bodies: vec![body(
                3,
                vec![
                    Op::Str(0, 0),
                    Op::Format(1, 0, 0),
                    Op::Release(0),
                    Op::Return(1),
                ],
            )],
            ..Program::default()
        };
        optimize(&mut program);
        assert_eq!(
            program.bodies[0]
                .code
                .iter()
                .filter(|op| matches!(op, Op::Release(0)))
                .count(),
            1
        );
    }

    #[test]
    fn a_dead_non_consuming_use_is_released_immediately() {
        let mut program = Program {
            bodies: vec![body(
                2,
                vec![Op::Str(0, 0), Op::Format(1, 0, 0), Op::Return(1)],
            )],
            ..Program::default()
        };

        optimize(&mut program);

        assert_eq!(
            program.bodies[0].code,
            vec![
                Op::Str(0, 0),
                Op::Format(1, 0, 0),
                Op::Release(0),
                Op::Return(1),
            ]
        );
    }

    #[test]
    fn a_projection_borrows_a_stable_local_base() {
        let mut program = Program {
            bodies: vec![body(
                4,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Int(2, 0),
                    Op::ReadPath(
                        3,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Return(3),
                ],
            )],
            paths: vec![vec![Proj::Index(2)]],
            ..Program::default()
        };
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];

        optimize(&mut program);

        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: OperandMode::Borrow
                }
            )
        ));
    }

    #[test]
    fn projection_borrowing_refuses_consumed_and_mutated_owners() {
        for change in [
            Op::Call(4, Callee::Fn(crate::check::types::FnId(0)), 0, 1, 0),
            Op::IterElem(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
                2,
            ),
        ] {
            let mut caller = body(
                5,
                vec![
                    Op::Load(
                        1,
                        Operand {
                            place: Place {
                                root: Root::Local(0),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Int(2, 0),
                    change,
                    Op::ReadPath(
                        3,
                        Operand {
                            place: Place {
                                root: Root::Local(1),
                                path: 0,
                            },
                            mode: OperandMode::Copy,
                        },
                    ),
                    Op::Return(3),
                ],
            );
            caller.params = vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                1
            ];
            let mut program = Program {
                bodies: vec![caller],
                paths: vec![vec![Proj::Index(2)]],
                ..Program::default()
            };
            optimize(&mut program);
            assert!(matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Copy,
                        ..
                    }
                )
            ));
        }
    }

    fn argument_program(between: Vec<Op>) -> Program {
        let mut code = vec![Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        )];
        code.extend(between);
        code.extend([
            Op::Assign(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Call(3, Callee::Fn(crate::check::types::FnId(0)), 2, 1, 0),
            Op::Return(3),
        ]);
        let mut caller = body(5, code);
        caller.params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        let mut callee = body(3, vec![Op::Format(2, 0, 0), Op::Return(2)]);
        callee.params = caller.params.clone();
        Program {
            bodies: vec![caller, callee],
            fns: vec![crate::vm::code::BodyId(1)],
            ..Program::default()
        }
    }

    #[test]
    fn a_call_argument_borrows_its_stable_owner_through_seating() {
        let mut program = argument_program(vec![Op::Int(4, 7)]);
        optimize(&mut program);
        assert_eq!(
            program.bodies[0].code[0],
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: OperandMode::Borrow
                }
            )
        );
        assert!(program.bodies[0].code.contains(&Op::Assign(
            2,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0
                },
                mode: OperandMode::Move
            }
        )));
        assert!(!program.bodies[0].code.contains(&Op::Release(0)));
    }

    #[test]
    fn call_argument_borrowing_refuses_owner_changes_and_unknown_intervals() {
        for between in [
            vec![Op::Int(0, 2)],
            vec![Op::Store(
                Place {
                    root: Root::Local(0),
                    path: 0,
                },
                Operand {
                    place: Place {
                        root: Root::Local(4),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )],
            vec![Op::Release(0)],
            vec![Op::Assign(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            )],
            vec![Op::Load(
                4,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            )],
            vec![Op::Call(
                4,
                Callee::Fn(crate::check::types::FnId(0)),
                4,
                0,
                0,
            )],
            vec![Op::CallDefault(4, super::super::code::BodyId(0))],
            vec![Op::JumpIfFalse(0, 2)],
        ] {
            let mut program = argument_program(between);
            optimize(&mut program);
            assert!(!matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    }
                )
            ));
        }
    }

    #[test]
    fn call_argument_borrowing_refuses_cells_and_resource_owners() {
        let mut cell = argument_program(Vec::new());
        cell.bodies[0].cells.push(0);
        optimize(&mut cell);
        assert!(matches!(
            cell.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));

        let mut resource = argument_program(Vec::new());
        resource.bodies[0].params[0].ownership = OwnershipClass::Linear;
        optimize(&mut resource);
        assert!(matches!(
            resource.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));
    }

    #[test]
    fn call_argument_borrowing_checks_the_complete_call_boundary() {
        let call = Callee::Fn(crate::check::types::FnId(0));
        for code in [
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 0, 2, 0),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(0, call, 1, 1, 0),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 1, 1, 1),
            ],
            vec![
                Op::Load(
                    1,
                    Operand {
                        place: Place {
                            root: Root::Local(0),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
                Op::Call(3, call, 1, 1, 0),
                Op::Assign(
                    4,
                    Operand {
                        place: Place {
                            root: Root::Local(1),
                            path: 0,
                        },
                        mode: OperandMode::Copy,
                    },
                ),
            ],
        ] {
            let mut program = argument_program(Vec::new());
            let count = code
                .iter()
                .find_map(|op| match op {
                    Op::Call(_, _, _, count, _) => Some(*count),
                    _ => None,
                })
                .unwrap();
            let declaration = program.bodies[1].params[0];
            program.bodies[1].params.resize(count as usize, declaration);
            program.bodies[0] = body(5, code);
            program.bodies[0].params = vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                1
            ];
            program.paths.push(Vec::new());
            program.writebacks.push(vec![super::super::code::Writeback {
                param: 0,
                ownership: crate::vm::code::OwnershipClass::Counted,
                source: crate::vm::code::Operand {
                    place: crate::vm::code::Place {
                        root: Root::Local(4),
                        path: 0,
                    },
                    mode: crate::vm::code::Mode::Move,
                },
                span: Span::new(0, 0),
                return_plan: 0,
            }]);
            optimize(&mut program);
            assert!(!matches!(
                program.bodies[0].code[0],
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    }
                )
            ));
        }
    }

    #[test]
    fn call_argument_borrowing_stays_inside_one_control_flow_block() {
        let mut program = argument_program(Vec::new());
        program.bodies[0].code.push(Op::Jump(1));
        program.bodies[0].spans.push(Span::new(0, 0));
        program.bodies[0].scalar_results.push(None);
        program.bodies[0]
            .result_ownership
            .push(OwnershipClass::None);
        program.bodies[0].unwind.push(0);
        optimize(&mut program);
        assert!(matches!(
            program.bodies[0].code[0],
            Op::Load(
                _,
                Operand {
                    mode: OperandMode::Copy,
                    ..
                }
            )
        ));
    }

    #[test]
    fn immediate_scalar_registers_need_no_release() {
        let mut program = Program {
            bodies: vec![body(
                2,
                vec![Op::Int(0, 7), Op::Format(1, 0, 0), Op::Return(1)],
            )],
            ..Program::default()
        };
        program.bodies[0].scalar[0] = true;

        optimize(&mut program);

        assert!(
            !program.bodies[0]
                .code
                .iter()
                .any(|op| matches!(op, Op::Release(0)))
        );
    }

    #[test]
    fn conditional_edges_release_only_the_values_dead_on_that_edge() {
        let mut program = Program {
            bodies: vec![body(
                4,
                vec![
                    Op::Bool(0, true),
                    Op::Str(1, 0),
                    Op::JumpIfFalse(0, 5),
                    Op::Format(2, 1, 0),
                    Op::Return(2),
                    Op::Unit(3),
                    Op::Return(3),
                ],
            )],
            ..Program::default()
        };

        optimize(&mut program);

        let code = &program.bodies[0].code;
        let Op::JumpIfFalse(_, target) = code[2] else {
            panic!("the conditional remains a conditional")
        };
        assert!(matches!(code[3], Op::Release(0)));
        assert!(matches!(code[target as usize], Op::Release(0)));
        assert!(matches!(code[target as usize + 1], Op::Release(1)));
        let Op::Jump(target) = code[target as usize + 2] else {
            panic!("the split edge rejoins the original target")
        };
        assert!(matches!(code[target as usize], Op::Unit(3)));
    }
}
