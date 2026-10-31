use crate::vm::code::{
    Body, CaptureSrc, CleanupPlan, Mode as OperandMode, Op, Operand, OwnershipClass, Place,
    PlanKind, Program, Proj, Reg, Root, Writeback,
};

use super::liveness::successors;
use super::releases::{consumes, in_range};
use super::{Acquisition, OwnershipFlow, block_starts};

#[derive(Clone, PartialEq, Eq)]
struct PhysicalOwner {
    drop: crate::vm::code::CleanupDrop,
    acquired: usize,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct PhysicalState {
    owners: Vec<PhysicalOwner>,
    /// The register holding the argument a `close` retires, which no plan names.
    retiring: Option<Reg>,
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
                    drop: crate::vm::code::CleanupDrop {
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
            drop: crate::vm::code::CleanupDrop {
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
                        drop: crate::vm::code::CleanupDrop { slot: reg, moved },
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

    fn entries(&self, anchor: &CleanupPlan) -> Vec<crate::vm::code::CleanupDrop> {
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
                        .expect("an owner for every anchored drop")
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

struct PhysicalInput<'body> {
    body: &'body Body,
    paths: &'body [Vec<Proj>],
    captures: &'body [Vec<CaptureSrc>],
    writebacks: &'body [Vec<Writeback>],
    cleanups: &'body [CleanupPlan],
    acquisitions: &'body std::collections::HashMap<usize, Vec<Acquisition>>,
    bindings: &'body std::collections::HashMap<Reg, usize>,
}

pub(crate) fn annotate_disposition(
    program: &mut Program,
    id: crate::vm::code::BodyId,
    events: &[Acquisition],
    plans: &mut std::collections::HashMap<CleanupPlan, u32>,
) {
    fn intern(
        cleanups: &mut Vec<CleanupPlan>,
        plans: &mut std::collections::HashMap<CleanupPlan, u32>,
        entries: Vec<crate::vm::code::CleanupDrop>,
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
                .map_or(body.code.len(), |entry| entry.0);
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
                .map_or(body.code.len(), |entry| entry.0);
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
