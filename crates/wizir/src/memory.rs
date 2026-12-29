//! WIR-M ownership insertion: source moves stay fixed, liveness strengthens copies and
//! retires residues.

mod borrows;
#[cfg(debug_assertions)]
mod invariants;
mod liveness;
mod physical;
mod releases;
mod scalars;

#[cfg(not(target_family = "wasm"))]
pub use liveness::live_in;
pub use physical::{annotate_disposition, annotate_vacancies, register_holds_resource};

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use crate::code::{Mode as OperandMode, Operand, Place, local_operand, local_place, operand};

use crate::code::{
    Access, Body, BodyId, DictionaryCallDecl, Op, OwnershipClass, ParamMode, Program, Proj, Reg,
    Root, Tables, shadow_in,
};
use crate::types::Context;
use crate::verify;
use borrows::{CallBorrows, borrow_call_arguments, borrow_projection_bases};
use liveness::{PlanOwned, body_flows, plan_flows, plan_named, root_local, solve_liveness};
use releases::insert_releases;
use scalars::propagate_scalars;

#[derive(Debug)]
pub struct OwnershipFlow {
    starts: Vec<usize>,
    states: Vec<Vec<OwnershipClass>>,
}

impl OwnershipFlow {
    pub fn new(program: &Program, body: &Body) -> Self {
        Self::of_tables(program.tables(), body)
    }

    fn of_tables(tables: Tables<'_>, body: &Body) -> Self {
        let starts = block_heads(body);
        let mut initial = vec![OwnershipClass::None; body.registers as usize];
        for (slot, param) in body.params.iter().enumerate() {
            initial[slot] = param.ownership;
        }
        let states = forward_blocks(
            &body.code,
            &starts,
            initial,
            |_, pcs, state: &mut Vec<OwnershipClass>| {
                for pc in pcs {
                    Self::step_in(tables, body, pc, state);
                }
            },
            |previous, state| join_classes(previous, state),
        );
        Self {
            starts,
            states: states
                .into_iter()
                .map(|state| {
                    state.unwrap_or_else(|| vec![OwnershipClass::None; body.registers as usize])
                })
                .collect(),
        }
    }

    pub fn walk(
        &self,
        program: &Program,
        body: &Body,
        mut visit: impl FnMut(usize, &[OwnershipClass]),
    ) {
        for (block, entry) in self.states.iter().enumerate() {
            let mut state = entry.clone();
            for pc in block_range(&self.starts, block, body.code.len()) {
                visit(pc, &state);
                Self::step(program, body, pc, &mut state);
            }
        }
    }

    fn step(program: &Program, body: &Body, pc: usize, state: &mut [OwnershipClass]) {
        Self::step_in(program.tables(), body, pc, state);
    }

    fn walk_in(
        &self,
        tables: Tables<'_>,
        body: &Body,
        mut visit: impl FnMut(usize, &[OwnershipClass]),
    ) {
        for (block, entry) in self.states.iter().enumerate() {
            let mut state = entry.clone();
            for pc in block_range(&self.starts, block, body.code.len()) {
                visit(pc, &state);
                Self::step_in(tables, body, pc, &mut state);
            }
        }
    }

    fn step_in(program: Tables<'_>, body: &Body, pc: usize, state: &mut [OwnershipClass]) {
        let op = body.code[pc];
        let stored = match op {
            Op::TupleWrite(Root::Local(dst), 0, _, _, ownership) => Some((dst, ownership)),
            Op::Store(local_place!(dst), operand) => {
                Some((dst, root_class(body, state, operand.place.root)))
            }
            _ => None,
        };
        let restored: Vec<_> = match op {
            Op::Call(_, _, _, _, writebacks) => program.writebacks[writebacks as usize]
                .iter()
                .filter_map(|writeback| match writeback.source.place.root {
                    Root::Local(reg)
                        if program.paths[writeback.source.place.path as usize].is_empty() =>
                    {
                        Some((reg, state[reg as usize]))
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let effects = op.effects(program);
        for reg in effects.changes() {
            if effects.empties(reg) {
                state[reg as usize] = OwnershipClass::None;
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

/// The registers holding a linear value before each instruction that has any, by pc.
#[derive(Debug)]
pub struct LinearRegisters(Vec<(u32, Box<[Reg]>)>);

impl LinearRegisters {
    pub fn of(program: &Program, body: &Body) -> Self {
        let mut before = Vec::new();
        OwnershipFlow::new(program, body).walk(program, body, |pc, classes| {
            let linear: Box<[Reg]> = (0..classes.len() as Reg)
                .filter(|reg| classes[*reg as usize].is_linear())
                .collect();
            if !linear.is_empty() {
                before.push((pc as u32, linear));
            }
        });
        Self(before)
    }

    pub fn before(&self, pc: usize) -> &[Reg] {
        self.0
            .binary_search_by_key(&(pc as u32), |entry| entry.0)
            .map_or(&[], |at| &self.0[at].1)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Acquisition {
    pub pc: usize,
    pub reg: Reg,
    pub binding: bool,
}

struct RetainedRegisters<'body> {
    params: Reg,
    cells: &'body [Reg],
    /// A binding a shadow keeps to its block's end leaves its register only by `Release`,
    /// whose run-time test fills the shadow ([ADR-0209]).
    shadows: &'body [Reg],
    /// A binding held to its block's end leaves its register only by its `Cleanup` or `Release`; a
    /// temporary a `Cleanup` ends is read by it, so liveness keeps it until then.
    cleanup_slots: Vec<Reg>,
    borrowed_roots: Vec<Reg>,
    borrowed_values: Vec<Vec<Root>>,
}

impl RetainedRegisters<'_> {
    fn unretained(&self, src: Reg) -> bool {
        shadow_in(self.shadows, src).is_none()
            && self.borrowed_values[src as usize].is_empty()
            && !self.cells.contains(&src)
            && !self.cleanup_slots.contains(&src)
            && !self.borrowed_roots.contains(&src)
    }

    /// The register a dead copy may move out of instead: one nothing reads again, not even a plan.
    fn dead_copy(&self, source: Operand, live: &[bool]) -> Option<Reg> {
        let local_operand!(src, _, OperandMode::Copy) = source else {
            return None;
        };
        (!live[src as usize] && src >= self.params && self.unretained(src)).then_some(src)
    }
}

pub fn optimize(program: &mut Program, movable_inouts: &[Vec<Reg>]) {
    assert_eq!(movable_inouts.len(), program.bodies.len());
    let borrowable = borrowable_params(&program.bodies, program.tables());
    let load_classes: Vec<_> = program
        .bodies
        .iter()
        .map(|body| copy_load_classes(program, body))
        .collect();
    let Program {
        bodies,
        fns,
        dictionary_calls,
        bound_calls,
        paths,
        captures,
        cleanups,
        writebacks,
        ..
    } = program;
    let tables = Tables {
        paths,
        captures,
        cleanups,
        writebacks,
        bound_calls,
        dictionary_calls,
    };
    for (index, (body, load_classes)) in bodies.iter_mut().zip(&load_classes).enumerate() {
        optimize_body(
            body,
            tables,
            fns,
            dictionary_calls,
            load_classes,
            &borrowable,
            &movable_inouts[index],
        );
    }
}

fn borrowed_roots(code: &[Op]) -> impl Iterator<Item = Reg> {
    code.iter().filter_map(|op| match op {
        Op::Load(_, local_operand!(root, _, OperandMode::Borrow)) => Some(*root),
        _ => None,
    })
}

/// Per register, the roots it holds a borrow of, followed through moves.
fn borrowed_values(code: &[Op], registers: usize) -> Vec<Vec<Root>> {
    let mut borrowed_values = vec![Vec::new(); registers];
    let mut transfers = vec![Vec::new(); registers];
    let mut pending_borrows = Vec::new();
    for op in code {
        match *op {
            Op::Load(dst, operand!(root, _, OperandMode::Borrow)) => {
                pending_borrows.push((dst, root));
            }
            Op::Assign(dst, local_operand!(src, _))
            | Op::Load(dst, local_operand!(src, OperandMode::Move))
            | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
                transfers[src as usize].push(dst);
            }
            _ => {}
        }
    }
    while let Some((reg, root)) = pending_borrows.pop() {
        let roots = &mut borrowed_values[reg as usize];
        if roots.contains(&root) {
            continue;
        }
        roots.push(root);
        pending_borrows.extend(transfers[reg as usize].iter().map(|&dst| (dst, root)));
    }
    borrowed_values
}

fn block_heads(body: &Body) -> Vec<usize> {
    let mut starts = verify::block_starts(body);
    starts.retain(|&start| start == 0 || start < body.code.len());
    starts
}

fn forward_blocks<State: Clone>(
    code: &[Op],
    starts: &[usize],
    initial: State,
    mut transfer: impl FnMut(usize, Range<usize>, &mut State),
    mut join: impl FnMut(&mut State, &State) -> bool,
) -> Vec<Option<State>> {
    let mut states = vec![None; starts.len()];
    states[0] = Some(initial);
    let mut queue = VecDeque::from([0]);
    while let Some(block) = queue.pop_front() {
        let pcs = block_range(starts, block, code.len());
        let end = pcs.end;
        let mut state = states[block].clone().expect("a scheduled block");
        transfer(block, pcs, &mut state);
        if end == 0 {
            continue;
        }
        for next in verify::successors(code[end - 1], end).into_iter().flatten() {
            if next >= code.len() {
                continue;
            }
            let target = starts
                .binary_search(&next)
                .expect("a successor starts a block");
            let changed = if let Some(previous) = &mut states[target] {
                join(previous, &state)
            } else {
                states[target] = Some(state.clone());
                true
            };
            if changed && !queue.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    states
}

fn join_classes(previous: &mut [OwnershipClass], state: &[OwnershipClass]) -> bool {
    let mut changed = false;
    for (old, new) in previous.iter_mut().zip(state) {
        let joined = (*old).max(*new);
        changed |= *old != joined;
        *old = joined;
    }
    changed
}

fn block_range(starts: &[usize], block: usize, code_len: usize) -> Range<usize> {
    starts[block]..starts.get(block + 1).copied().unwrap_or(code_len)
}

fn root_class(body: &Body, classes: &[OwnershipClass], root: Root) -> OwnershipClass {
    match root {
        Root::Local(reg) => classes[reg as usize],
        Root::Capture(capture) => body.captures[capture as usize].ownership,
    }
}

#[derive(Clone, Default)]
struct SeatingLoans(BTreeMap<Reg, Vec<Root>>);

impl SeatingLoans {
    fn step(&mut self, op: Op, tables: Tables<'_>) {
        let loan = match op {
            Op::Load(dst, operand!(root, _, OperandMode::Borrow)) => {
                let mut roots = root_local(root)
                    .and_then(|src| self.0.get(&src))
                    .cloned()
                    .unwrap_or_default();
                if !roots.contains(&root) {
                    roots.push(root);
                }
                Some((dst, roots))
            }
            Op::Assign(dst, local_operand!(src, OperandMode::Move))
            | Op::Load(dst, local_operand!(src, OperandMode::Move))
            | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
                self.0.get(&src).cloned().map(|roots| (dst, roots))
            }
            _ => None,
        };
        if !self.0.is_empty() {
            for (reg, access) in op.effects(tables).accesses {
                if access.changes() && !matches!(access, Access::Update(_)) {
                    self.0.remove(&reg);
                }
            }
        }
        if let Some((dst, roots)) = loan {
            self.0.insert(dst, roots);
        }
    }

    fn join(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (&reg, roots) in &other.0 {
            let held = self.0.entry(reg).or_default();
            for &root in roots {
                if !held.contains(&root) {
                    held.push(root);
                    changed = true;
                }
            }
        }
        changed
    }
}

fn loans_at_calls(program: &Program, body: &Body, live_in: &[Vec<bool>]) -> Vec<Vec<Root>> {
    let tables = program.tables();
    let mut used = vec![Vec::new(); body.code.len()];
    if !body
        .code
        .iter()
        .any(|op| matches!(op, Op::Load(_, operand!(_, _, OperandMode::Borrow))))
    {
        return used;
    }
    let starts = block_heads(body);
    let entries = forward_blocks(
        &body.code,
        &starts,
        SeatingLoans::default(),
        |_, pcs, loans| {
            for pc in pcs {
                loans.step(body.code[pc], tables);
            }
        },
        SeatingLoans::join,
    );
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(mut loans) = entry else { continue };
        for pc in block_range(&starts, block, body.code.len()) {
            let op = body.code[pc];
            if let Op::Call(_, _, _, _, writebacks) = op
                && !tables.writebacks[writebacks as usize].is_empty()
            {
                for (&reg, roots) in &loans.0 {
                    if live_in[pc][reg as usize] {
                        used[pc].extend(roots);
                    }
                }
            }
            loans.step(op, tables);
        }
    }
    used
}

/// Runs before the frame's plans are placed, so a linear owner's plans name the path it moves. A
/// place stays whole while a borrow of its root is live, when a resource's `close` would see it
/// after a failure, and when its value may reach a channel and its owner is held to its block's
/// end ([ADR-0209]): a captured variable, a closure's cell, or a copyable owner a plan holds.
pub fn strengthen_inout_seating(
    program: &mut Program,
    id: BodyId,
    (closed, reaching): (&[Place], &[Place]),
) {
    let body = program.body(id);
    let registers = body.registers as usize;
    let (live_in, _) = solve_liveness(&body.code, &body_flows(body, program.tables()), registers);
    let loans = loans_at_calls(program, body, &live_in);
    let plan_held = PlanOwned::of(body, program.tables(), &plan_named(body, program.tables()));
    let mut replacements = Vec::new();
    OwnershipFlow::new(program, body).walk(program, body, |pc, classes| {
        let Op::Call(_, _, _, _, writebacks) = body.code[pc] else {
            return;
        };
        let mut entries = program.writebacks[writebacks as usize].clone();
        let mut changed = false;
        for entry in &mut entries {
            let operand!(root, path, OperandMode::Copy) = entry.source else {
                continue;
            };
            let held = match root {
                Root::Local(reg) => {
                    let owner = shadow_in(&body.shadows, reg).unwrap_or(reg);
                    body.cells.contains(&reg)
                        || (!classes[reg as usize].is_linear() && plan_held.before(pc, owner))
                }
                Root::Capture(_) => true,
            };
            if !program.paths[path as usize]
                .iter()
                .any(|proj| matches!(proj, Proj::Slice(_)))
                && !closed.contains(&entry.source.place)
                && (!held || !reaching.contains(&entry.source.place))
                && !loans[pc].contains(&root)
            {
                entry.source.mode = OperandMode::Move;
                changed = true;
            }
        }
        if changed {
            replacements.push((pc, entries));
        }
    });
    for (pc, entries) in replacements {
        #[cfg(debug_assertions)]
        if let Op::Call(_, _, _, _, before) = program.body(id).code[pc] {
            assert!(
                invariants::is_safe_seating(&program.writebacks[before as usize], &entries),
                "inout seating relation"
            );
        }
        let pushed = program.push_writebacks(entries);
        if let Op::Call(_, _, _, _, current) = &mut program.bodies[id.0 as usize].code[pc] {
            *current = pushed;
        }
    }
}

/// A by-value argument may be lent when the callee only reads it; a parameter the callee moves
/// out of, or one its cleanup releases at its return ([ADR-0209]), owns its argument.
pub(crate) fn borrowable_params(bodies: &[Body], tables: Tables<'_>) -> Vec<Vec<bool>> {
    bodies
        .iter()
        .map(|body| {
            let owned = consumed_slots(body, tables);
            body.params
                .iter()
                .enumerate()
                .map(|(reg, param)| {
                    !param.ownership.is_linear()
                        && param.mode == ParamMode::ByValue
                        && !owned.contains(&(reg as Reg))
                })
                .collect()
        })
        .collect()
}

/// The registers a body's cleanup releases or its code moves a value or a part out of.
fn consumed_slots(body: &Body, tables: Tables<'_>) -> Vec<Reg> {
    body.code
        .iter()
        .flat_map(|op| {
            let cleanup = matches!(op, Op::Cleanup(..));
            op.effects(tables)
                .accesses
                .into_iter()
                .filter(move |(_, access)| {
                    matches!(access, Access::Take(_) | Access::Update(_))
                        || cleanup && access.reads()
                })
                .map(|(reg, _)| reg)
        })
        .collect()
}

fn copy_load_classes(program: &Program, body: &Body) -> Vec<OwnershipClass> {
    let classes = OwnershipFlow::new(program, body);
    let mut loads = vec![OwnershipClass::None; body.code.len()];
    classes.walk(program, body, |pc, state| {
        if let Op::Load(_, local_operand!(owner, OperandMode::Copy)) = body.code[pc] {
            loads[pc] = state[owner as usize];
        }
    });
    loads
}

fn optimize_body(
    body: &mut Body,
    tables: Tables<'_>,
    fns: &[BodyId],
    dictionary_calls: &[DictionaryCallDecl],
    load_classes: &[OwnershipClass],
    borrowable: &[Vec<bool>],
    movable_inouts: &[Reg],
) {
    let owned = PlanOwned::of(body, tables, &plan_named(body, tables));
    let flows = body_flows(body, tables);
    let (_, live_out) = solve_liveness(&body.code, &flows, body.registers as usize);
    borrow_call_arguments(
        body,
        load_classes,
        &CallBorrows {
            flows: &flows,
            live_out: &live_out,
            writebacks: tables.writebacks,
            fns,
            dictionary_calls,
            borrowable,
            owned: &owned,
        },
    );
    let planned = plan_flows(body, tables);
    let (_, plan_live_out) = solve_liveness(&body.code, &planned, body.registers as usize);
    strengthen_copies(
        body,
        tables,
        &planned,
        &plan_live_out,
        movable_inouts,
        &owned,
    );
    // The rewrites preserve liveness: a moving load's added definition is also a use.
    borrow_projection_bases(body, tables, &live_out, &owned);
    insert_releases(body, tables);
}

/// Scalar copy propagation over every body, after ownership insertion.
pub fn propagate(program: &mut Program) {
    let Program {
        types,
        bodies,
        dictionary_calls,
        bound_calls,
        paths,
        captures,
        cleanups,
        writebacks,
        numbers,
        decompositions,
        fns,
        consts,
        world,
        conformances,
        ..
    } = program;
    let context = Context::of_parts(
        Tables {
            paths,
            captures,
            cleanups,
            writebacks,
            bound_calls,
            dictionary_calls,
        },
        numbers,
        decompositions,
        world,
        fns,
        consts,
        conformances,
        bodies,
        types,
    );
    for body in bodies.iter_mut() {
        propagate_scalars(body, &context);
    }
}

/// The registers a block-end `Cleanup` instruction ends.
fn cleaned_slots(body: &Body, tables: Tables<'_>) -> Vec<Reg> {
    body.code
        .iter()
        .filter(|op| matches!(op, Op::Cleanup(..)))
        .flat_map(|op| op.effects(tables).uses().collect::<Vec<_>>())
        .collect()
}

/// `live_out` counts plan reads: a copy whose source a later plan still names stays a copy.
fn strengthen_copies(
    body: &mut Body,
    tables: Tables<'_>,
    flows: &[liveness::Flow],
    live_out: &[Vec<bool>],
    movable_inouts: &[Reg],
    owned: &PlanOwned,
) {
    let retained = RetainedRegisters {
        params: body.param_count(),
        cells: &body.cells,
        shadows: &body.shadows,
        cleanup_slots: cleaned_slots(body, tables)
            .into_iter()
            .filter(|&reg| reg < body.shadow_end)
            .collect(),
        // A callee's borrowed parameter reads the root while the borrow is live.
        borrowed_roots: borrowed_roots(&body.code).collect(),
        borrowed_values: borrowed_values(&body.code, body.registers as usize),
    };
    let replacements: BTreeMap<Reg, Vec<bool>> = movable_inouts
        .iter()
        .copied()
        .filter(|&reg| {
            body.params.get(reg as usize).is_some_and(|param| {
                param.mode == ParamMode::Inout && param.ownership == OwnershipClass::Counted
            }) && !owned.names(reg)
                && retained.unretained(reg)
        })
        .map(|reg| (reg, must_replace(body, flows, reg)))
        .collect();
    for (pc, op) in body.code.iter_mut().enumerate() {
        #[cfg(debug_assertions)]
        let before = *op;
        *op = strengthen_copy(*op, &live_out[pc], &retained);
        if let Op::Load(dst, source) | Op::Assign(dst, source) = op
            && let local_operand!(src, OperandMode::Copy) = *source
            && *dst != src
            && !live_out[pc][src as usize]
            && replacements
                .get(&src)
                .is_some_and(|proof| proof.get(pc + 1) == Some(&true))
        {
            source.mode = OperandMode::Move;
        }
        #[cfg(debug_assertions)]
        assert!(
            invariants::is_safe_rewrite(before, *op),
            "ownership strengthening relation"
        );
    }
}

fn must_replace(body: &Body, flows: &[liveness::Flow], reg: Reg) -> Vec<bool> {
    let mut proven = vec![false; body.code.len()];
    loop {
        let mut changed = false;
        for pc in (0..body.code.len()).rev() {
            if proven[pc] {
                continue;
            }
            let flow = &flows[pc];
            if !flow.uses.contains(&reg)
                && (body.code[pc].assigned_reg() == Some(reg)
                    || matches!(body.code[pc], Op::Store(local_place!(target), _) if target == reg))
            {
                proven[pc] = true;
                changed = true;
                continue;
            }
            if flow.uses.contains(&reg) || flow.defs.contains(&reg) {
                continue;
            }
            let successors = verify::successors(body.code[pc], pc + 1);
            let mut next = successors.into_iter().flatten();
            if let Some(first) = next.next()
                && first < proven.len()
                && proven[first]
                && next.all(|pc| pc < proven.len() && proven[pc])
            {
                proven[pc] = true;
                changed = true;
            }
        }
        if !changed {
            return proven;
        }
    }
}

/// Only a `Load` may move a part out and leave its root holed, as `is_safe_rewrite` allows.
fn strengthen_copy(op: Op, live: &[bool], retained: &RetainedRegisters<'_>) -> Op {
    let whole = |source: Operand| {
        retained
            .dead_copy(source, live)
            .filter(|_| source.place.path == 0)
    };
    match op {
        Op::Assign(dst, source) if whole(source).is_some() => Op::Assign(dst, as_move(source)),
        Op::Load(dst, source) if retained.dead_copy(source, live).is_some() => {
            Op::Load(dst, as_move(source))
        }
        Op::Store(target @ Place { path: 0, .. }, source)
            if whole(source).is_some_and(|src| root_local(target.root) != Some(src)) =>
        {
            Op::Store(target, as_move(source))
        }
        Op::WritePath(target, source) if whole(source).is_some() => {
            Op::WritePath(target, as_move(source))
        }
        Op::Some(dst, source) if whole(source).is_some() => Op::Some(dst, as_move(source)),
        other => other,
    }
}

fn as_move(source: Operand) -> Operand {
    Operand {
        mode: OperandMode::Move,
        ..source
    }
}
