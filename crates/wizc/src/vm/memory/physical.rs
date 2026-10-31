use std::collections::HashMap;

use crate::vm::code::{
    Body, BodyId, CaptureSrc, CleanupDrop, CleanupPlan, Mode as OperandMode, Op, Operand,
    OwnershipClass, Place, PlanKind, Program, Proj, Reg, Root, Writeback,
};

use super::releases::{consumes, in_range};
use super::{Acquisition, OwnershipFlow, block_heads, block_range, forward_blocks, root_class};

#[derive(Clone, PartialEq, Eq)]
struct PhysicalOwner {
    drop: CleanupDrop,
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
                    drop: CleanupDrop {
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
            drop: CleanupDrop {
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
        let Some(fields) = field_path(path) else {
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
        let Some(fields) = field_path(&input.paths[operand.place.path as usize]) else {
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
                        drop: CleanupDrop { slot: reg, moved },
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

    fn entries(&self, anchor: &CleanupPlan) -> Vec<CleanupDrop> {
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
    acquisitions: &'body HashMap<usize, Vec<Acquisition>>,
    bindings: &'body HashMap<Reg, usize>,
}

struct Disposition<'program> {
    body: &'program mut Body,
    paths: &'program [Vec<Proj>],
    captures: &'program [Vec<CaptureSrc>],
    writebacks: &'program mut Vec<Vec<Writeback>>,
    cleanups: &'program mut Vec<CleanupPlan>,
    plans: &'program mut HashMap<CleanupPlan, u32>,
    acquisitions: &'program HashMap<usize, Vec<Acquisition>>,
    bindings: &'program HashMap<Reg, usize>,
}

impl Disposition<'_> {
    fn input(&self) -> PhysicalInput<'_> {
        PhysicalInput {
            body: self.body,
            paths: self.paths,
            captures: self.captures,
            writebacks: self.writebacks,
            cleanups: self.cleanups,
            acquisitions: self.acquisitions,
            bindings: self.bindings,
        }
    }

    fn intern(&mut self, entries: Vec<CleanupDrop>, kind: PlanKind, retiring: Option<Reg>) -> u32 {
        intern_plan(
            self.cleanups,
            self.plans,
            CleanupPlan {
                retiring,
                entries,
                kind,
                vacancies: Vec::new(),
            },
        )
    }

    fn annotate(&mut self, pc: usize, state: &mut PhysicalState) {
        let original = self.body.unwind[pc];
        let before = state.clone();
        let entries = before.entries(&self.cleanups[original as usize]);
        let op = self.body.code[pc];
        let mut delivery = None;
        let mut return_entries = Vec::new();
        {
            let input = self.input();
            if let Op::Call(_, _, window, count, table) = op {
                let mut pending = before.clone();
                pending.call_transfer(&input, window, count, table);
                delivery = Some(pending.clone());
                for writeback in &input.writebacks[table as usize] {
                    return_entries
                        .push(pending.entries(&input.cleanups[writeback.return_plan as usize]));
                    pending.restore(&input, &before, writeback);
                }
            }
            state.transfer(&input, pc);
        }
        let kind = self.plan_kind(op, original, &before, state, delivery);
        self.body.unwind[pc] = self.intern(entries, kind, before.retiring);
        if let Op::Call(dst, callee, window, count, table) = op {
            let mut updated = self.writebacks[table as usize].clone();
            for (writeback, entries) in updated.iter_mut().zip(return_entries) {
                writeback.return_plan = self.intern(entries, PlanKind::Scope, before.retiring);
            }
            let index = if let Some(index) = self
                .writebacks
                .iter()
                .position(|existing| *existing == updated)
            {
                index as u32
            } else {
                let index = self.writebacks.len() as u32;
                self.writebacks.push(updated);
                index
            };
            self.body.code[pc] = Op::Call(dst, callee, window, count, index);
        }
    }

    fn plan_kind(
        &mut self,
        op: Op,
        original: u32,
        before: &PhysicalState,
        after: &PhysicalState,
        delivery: Option<PhysicalState>,
    ) -> PlanKind {
        let resume = match op {
            Op::Call(..) => {
                let pending = delivery.expect("a call transfer state");
                let entries = pending.owners.into_iter().map(|owner| owner.drop).collect();
                self.intern(entries, PlanKind::Scope, pending.retiring)
            }
            Op::Cleanup(..) => {
                let entries = after
                    .owners
                    .iter()
                    .map(|owner| owner.drop.clone())
                    .collect();
                self.intern(entries, PlanKind::Scope, after.retiring)
            }
            Op::MapLit(_, window, pairs, _) => {
                let entries = before
                    .owners
                    .iter()
                    .filter(|owner| !in_range(owner.drop.slot, window, pairs * 2))
                    .map(|owner| owner.drop.clone())
                    .collect();
                self.intern(entries, PlanKind::Scope, before.retiring)
            }
            _ => match self.cleanups[original as usize].kind {
                PlanKind::PendingCall { resume }
                    if self.cleanups[resume as usize].retiring != before.retiring =>
                {
                    let entries = self.cleanups[resume as usize].entries.clone();
                    self.intern(entries, PlanKind::Scope, before.retiring)
                }
                kind => return kind,
            },
        };
        PlanKind::PendingCall { resume }
    }
}

struct VacancyClaim {
    pc: usize,
    plan: u32,
    state: Vec<Place>,
    transferred: Vec<Place>,
    returns: Vec<Vec<Place>>,
}

pub(crate) fn annotate_disposition(
    program: &mut Program,
    id: BodyId,
    events: &[Acquisition],
    plans: &mut HashMap<CleanupPlan, u32>,
) {
    let (acquisitions, bindings) = acquisition_tables(program.body(id), events);
    let starts = block_heads(program.body(id));
    let states = physical_block_states(program, id, &starts, &acquisitions, &bindings);
    let Program {
        bodies,
        cleanups,
        writebacks,
        paths,
        captures,
        ..
    } = program;
    let mut disposition = Disposition {
        body: &mut bodies[id.0 as usize],
        paths,
        captures,
        writebacks,
        cleanups,
        plans,
        acquisitions: &acquisitions,
        bindings: &bindings,
    };
    for (block, state) in states.into_iter().enumerate() {
        let Some(mut state) = state else {
            continue;
        };
        for pc in block_range(&starts, block, disposition.body.code.len()) {
            disposition.annotate(pc, &mut state);
        }
    }
}

pub(crate) fn annotate_vacancies(program: &mut Program, plans: &mut HashMap<CleanupPlan, u32>) {
    for index in 0..program.bodies.len() {
        for claim in vacancy_claims(program, &program.bodies[index]) {
            apply_vacancy_claim(program, plans, index, claim);
        }
    }
}

fn field_path(path: &[Proj]) -> Option<Vec<u32>> {
    path.iter()
        .map(|projection| match projection {
            Proj::Field(field) => Some(*field),
            _ => None,
        })
        .collect()
}

fn intern_plan(
    cleanups: &mut Vec<CleanupPlan>,
    plans: &mut HashMap<CleanupPlan, u32>,
    plan: CleanupPlan,
) -> u32 {
    if let Some(&index) = plans.get(&plan) {
        return index;
    }
    let index = cleanups.len() as u32;
    cleanups.push(plan.clone());
    plans.insert(plan, index);
    index
}

fn acquisition_tables(
    body: &Body,
    events: &[Acquisition],
) -> (HashMap<usize, Vec<Acquisition>>, HashMap<Reg, usize>) {
    let mut acquisitions = HashMap::<usize, Vec<Acquisition>>::new();
    let mut bindings: HashMap<Reg, usize> = body
        .params
        .iter()
        .enumerate()
        .filter(|(_, param)| param.owns_linear())
        .map(|(reg, _)| (reg as Reg, reg))
        .collect();
    for event in events {
        acquisitions.entry(event.pc).or_default().push(*event);
        if event.binding {
            bindings.insert(event.reg, body.params.len() + event.pc + 1);
        }
    }
    (acquisitions, bindings)
}

fn physical_block_states(
    program: &Program,
    id: BodyId,
    starts: &[usize],
    acquisitions: &HashMap<usize, Vec<Acquisition>>,
    bindings: &HashMap<Reg, usize>,
) -> Vec<Option<PhysicalState>> {
    let body = &program.bodies[id.0 as usize];
    let input = PhysicalInput {
        body,
        paths: &program.paths,
        captures: &program.captures,
        writebacks: &program.writebacks,
        cleanups: &program.cleanups,
        acquisitions,
        bindings,
    };
    forward_blocks(
        &body.code,
        starts,
        PhysicalState::initial(body),
        |_, pcs, state: &mut PhysicalState| {
            for pc in pcs {
                state.transfer(&input, pc);
            }
        },
        PhysicalState::join,
    )
}

fn vacancy_claims(program: &Program, body: &Body) -> Vec<VacancyClaim> {
    let flow = OwnershipFlow::new(program, body);
    let entries = forward_blocks(
        &body.code,
        &flow.starts,
        Vec::new(),
        |block, pcs, state: &mut Vec<Place>| {
            let mut classes = flow.states[block].clone();
            for pc in pcs {
                vacancy_step(program, body, pc, &classes, state);
                OwnershipFlow::step(program, body, pc, &mut classes);
            }
        },
        |previous, state| {
            let old = previous.len();
            for place in state {
                if !previous.contains(place) {
                    previous.push(*place);
                }
            }
            previous.len() != old
        },
    );
    let mut claims = Vec::new();
    for (block, initial) in flow.states.iter().enumerate() {
        let mut state = entries[block].clone().unwrap_or_default();
        let mut classes = initial.clone();
        for pc in block_range(&flow.starts, block, body.code.len()) {
            let (transferred, returns) = vacancies_in_flight(program, body, pc, &classes, &state);
            claims.push(VacancyClaim {
                pc,
                plan: body.unwind[pc],
                state: state.clone(),
                transferred,
                returns,
            });
            vacancy_step(program, body, pc, &classes, &mut state);
            OwnershipFlow::step(program, body, pc, &mut classes);
        }
    }
    claims
}

fn apply_vacancy_claim(
    program: &mut Program,
    plans: &mut HashMap<CleanupPlan, u32>,
    index: usize,
    claim: VacancyClaim,
) {
    let VacancyClaim {
        pc,
        plan,
        state,
        transferred,
        returns,
    } = claim;
    let mut plan = decorate_plan(program, plans, plan, &state);
    if let PlanKind::PendingCall { resume } = program.cleanups[plan as usize].kind {
        let resume = decorate_plan(program, plans, resume, &transferred);
        let mut claim = program.cleanups[plan as usize].clone();
        claim.kind = PlanKind::PendingCall { resume };
        plan = intern_plan(&mut program.cleanups, plans, claim);
    }
    program.bodies[index].unwind[pc] = plan;
    if let Op::Call(_, _, _, _, table) = program.bodies[index].code[pc] {
        let mut writebacks = program.writebacks[table as usize].clone();
        for (writeback, state) in writebacks.iter_mut().zip(returns) {
            writeback.return_plan = decorate_plan(program, plans, writeback.return_plan, &state);
        }
        let table = program.intern_writebacks(writebacks);
        if let Op::Call(_, _, _, _, current) = &mut program.bodies[index].code[pc] {
            *current = table;
        }
    }
}

fn vacancy_step(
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
            let class = root_class(body, classes, place.root);
            if class == OwnershipClass::Linear && !state.contains(&place) {
                state.push(place);
            }
        }
        Op::WritePath(Place { root, path }, _) | Op::TupleWrite(root, path, _, _, _) => {
            state.retain(|place| *place != Place { root, path });
        }
        Op::Cleanup(_, plan) => state.retain(|place| !cleanup_drops_root(program, plan, place)),
        _ => {}
    }
}

fn vacancies_in_flight(
    program: &Program,
    body: &Body,
    pc: usize,
    classes: &[OwnershipClass],
    state: &[Place],
) -> (Vec<Place>, Vec<Vec<Place>>) {
    let in_window = |place: &Place, window: Reg, count: u32| matches!(place.root, Root::Local(root) if in_range(root, window, count));
    let mut transferred = state.to_vec();
    let mut returns = Vec::new();
    match body.code[pc] {
        Op::Call(_, _, window, count, table) => {
            transferred.retain(|place| !in_window(place, window, count));
            for writeback in &program.writebacks[table as usize] {
                let source = writeback.source;
                if source.mode != OperandMode::Move {
                    continue;
                }
                let path = &program.paths[source.place.path as usize];
                if path.is_empty() {
                    transferred.retain(|place| place.root != source.place.root);
                } else if matches!(path.last(), Some(Proj::Index(_))) {
                    let class = root_class(body, classes, source.place.root);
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
        Op::Cleanup(_, plan) => {
            transferred.retain(|place| !cleanup_drops_root(program, plan, place));
        }
        Op::MapLit(_, window, pairs, _) => {
            transferred.retain(|place| !in_window(place, window, pairs * 2));
        }
        _ => {}
    }
    (transferred, returns)
}

fn decorate_plan(
    program: &mut Program,
    plans: &mut HashMap<CleanupPlan, u32>,
    plan: u32,
    vacancies: &[Place],
) -> u32 {
    if program.cleanups[plan as usize].vacancies == vacancies {
        return plan;
    }
    let mut claim = program.cleanups[plan as usize].clone();
    claim.vacancies = vacancies.to_vec();
    intern_plan(&mut program.cleanups, plans, claim)
}

fn cleanup_drops_root(program: &Program, plan: u32, place: &Place) -> bool {
    matches!(place.root, Root::Local(root)
        if program.cleanups[plan as usize].entries.iter().any(|drop| drop.slot == root))
}
