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
pub(crate) use liveness::live_in;
pub(super) use physical::{annotate_disposition, annotate_vacancies};

use std::collections::VecDeque;
use std::ops::Range;

use crate::vm::code::{Mode as OperandMode, Operand, Place, local_operand, local_place, operand};

use super::code::{
    Body, BodyId, BoundCallDecl, CaptureSrc, CleanupPlan, DictionaryCallDecl, Op, OwnershipClass,
    ParamMode, Program, Proj, Reg, Root, Writeback, shadow_in,
};
use super::verify;
use borrows::{CallBorrows, borrow_call_arguments, borrow_projection_bases, plan_owned_registers};
use liveness::{body_flows, root_local, solve_liveness};
use releases::{clears, consumes, insert_releases};
use scalars::propagate_scalars;

pub(crate) struct OwnershipFlow {
    starts: Vec<usize>,
    states: Vec<Vec<OwnershipClass>>,
}

impl OwnershipFlow {
    pub(crate) fn new(program: &Program, body: &Body) -> Self {
        Self::of_tables(Tables::of(program), body)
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

    pub(crate) fn walk(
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
        Self::step_in(Tables::of(program), body, pc, state);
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
        for reg in 0..state.len() as Reg {
            if consumes(op, reg, program.captures) || clears(op, reg) {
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

/// The registers holding a linear value before each instruction that has any, by pc.
pub(crate) struct LinearRegisters(Vec<(u32, Box<[Reg]>)>);

impl LinearRegisters {
    pub(crate) fn of(program: &Program, body: &Body) -> Self {
        let mut before = Vec::new();
        OwnershipFlow::new(program, body).walk(program, body, |pc, classes| {
            let linear: Box<[Reg]> = (0..classes.len() as Reg)
                .filter(|reg| classes[*reg as usize] == OwnershipClass::Linear)
                .collect();
            if !linear.is_empty() {
                before.push((pc as u32, linear));
            }
        });
        Self(before)
    }

    pub(crate) fn before(&self, pc: usize) -> &[Reg] {
        self.0
            .binary_search_by_key(&(pc as u32), |entry| entry.0)
            .map_or(&[], |at| &self.0[at].1)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Acquisition {
    pub(super) pc: usize,
    pub(super) reg: Reg,
    pub(super) binding: bool,
}

#[derive(Clone, Copy)]
struct Tables<'program> {
    paths: &'program [Vec<Proj>],
    captures: &'program [Vec<CaptureSrc>],
    cleanups: &'program [CleanupPlan],
    writebacks: &'program [Vec<Writeback>],
    bound_calls: &'program [BoundCallDecl],
    dictionary_calls: &'program [DictionaryCallDecl],
}

impl<'program> Tables<'program> {
    fn of(program: &'program Program) -> Self {
        Self {
            paths: &program.paths,
            captures: &program.captures,
            cleanups: &program.cleanups,
            writebacks: &program.writebacks,
            bound_calls: &program.bound_calls,
            dictionary_calls: &program.dictionary_calls,
        }
    }
}

struct RetainedRegisters<'body> {
    params: Reg,
    cells: &'body [Reg],
    /// A binding a shadow keeps to its block's end leaves its register only by `Release`,
    /// whose run-time test fills the shadow ([ADR-0209]).
    shadows: &'body [Reg],
    cleanup_slots: Vec<Reg>,
    unwound: &'body [Reg],
    borrowed_roots: Vec<Reg>,
    borrowed_values: Vec<bool>,
}

impl RetainedRegisters<'_> {
    fn load_moves(&self, source: Operand, live: &[bool]) -> bool {
        let local_operand!(src, path, OperandMode::Copy) = source else {
            return false;
        };
        !live[src as usize]
            && !self.shadowed(src)
            && src >= self.params
            && (path == 0 || !self.borrowed_values[src as usize])
            && !self.cells.contains(&src)
            && !self.cleanup_slots.contains(&src)
            && !self.unwound.contains(&src)
            && !self.borrowed_roots.contains(&src)
    }

    fn shadowed(&self, reg: Reg) -> bool {
        shadow_in(self.shadows, reg).is_some()
    }

    fn dead_copy(&self, source: Operand, live: &[bool]) -> Option<Reg> {
        match source {
            local_operand!(src, OperandMode::Copy)
                if !live[src as usize] && !self.shadowed(src) =>
            {
                Some(src)
            }
            _ => None,
        }
    }
}

pub(super) fn optimize(program: &mut Program) {
    strengthen_inout_seating(program);
    let borrowable = borrowable_params(program);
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
    for (body, load_classes) in bodies.iter_mut().zip(&load_classes) {
        optimize_body(
            body,
            tables,
            fns,
            dictionary_calls,
            load_classes,
            &borrowable,
        );
    }
}

fn borrowed_roots(code: &[Op]) -> impl Iterator<Item = Reg> {
    code.iter().filter_map(|op| match op {
        Op::Load(_, local_operand!(root, _, OperandMode::Borrow)) => Some(*root),
        _ => None,
    })
}

fn borrowed_values(code: &[Op], registers: usize) -> Vec<bool> {
    let mut borrowed_values = vec![false; registers];
    let mut transfers = vec![Vec::new(); registers];
    let mut pending_borrows = Vec::new();
    for op in code {
        match *op {
            Op::Load(dst, operand!(_, _, OperandMode::Borrow)) => pending_borrows.push(dst),
            Op::Assign(dst, local_operand!(src, _))
            | Op::Load(dst, local_operand!(src, OperandMode::Move))
            | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
                transfers[src as usize].push(dst);
            }
            _ => {}
        }
    }
    while let Some(reg) = pending_borrows.pop() {
        if std::mem::replace(&mut borrowed_values[reg as usize], true) {
            continue;
        }
        pending_borrows.extend_from_slice(&transfers[reg as usize]);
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
        let joined = match (*old, *new) {
            (OwnershipClass::Linear, _) | (_, OwnershipClass::Linear) => OwnershipClass::Linear,
            (OwnershipClass::Counted, _) | (_, OwnershipClass::Counted) => OwnershipClass::Counted,
            _ => OwnershipClass::None,
        };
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

fn strengthen_inout_seating(program: &mut Program) {
    let mut replacements = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        let borrowed: Vec<_> = borrowed_roots(&body.code).collect();
        let cleanup = plan_owned_registers(Tables::of(program), body);
        let flow = OwnershipFlow::new(program, body);
        flow.walk(program, body, |pc, classes| {
            let Op::Call(_, _, _, _, writebacks) = body.code[pc] else {
                return;
            };
            let mut entries = program.writebacks[writebacks as usize].clone();
            let mut changed = false;
            for entry in &mut entries {
                let local_operand!(root, path, OperandMode::Copy) = entry.source else {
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
                invariants::is_safe_seating(&program.writebacks[before as usize], &entries),
                "inout seating relation"
            );
        }
        let pushed = program.push_writebacks(entries);
        if let Op::Call(_, _, _, _, current) = &mut program.bodies[body].code[pc] {
            *current = pushed;
        }
    }
}

/// A by-value argument may be lent when the callee only reads it; a parameter the callee's
/// cleanup releases, one held to its return ([ADR-0209]), owns its argument.
fn borrowable_params(program: &Program) -> Vec<Vec<bool>> {
    program
        .bodies
        .iter()
        .map(|body| {
            let cleaned: Vec<Reg> = body
                .code
                .iter()
                .filter_map(|op| match op {
                    Op::Cleanup(_, plan) => Some(&program.cleanups[*plan as usize].entries),
                    _ => None,
                })
                .flatten()
                .map(|drop| drop.slot)
                .collect();
            body.params
                .iter()
                .enumerate()
                .map(|(reg, param)| {
                    param.ownership != OwnershipClass::Linear
                        && param.mode == ParamMode::ByValue
                        && !cleaned.contains(&(reg as Reg))
                })
                .collect()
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
) {
    let unwound = plan_owned_registers(tables, body);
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
            owned: &unwound,
        },
    );
    strengthen_copies(body, tables.cleanups, &unwound, &live_out);
    // The rewrites preserve liveness: a moving load's added definition is also a use.
    borrow_projection_bases(body, tables, &live_out, &unwound);
    insert_releases(body, tables, &unwound);
}

/// Scalar copy propagation over every body, after ownership insertion.
pub(super) fn propagate(program: &mut Program) {
    let Program {
        bodies,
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
    for body in bodies.iter_mut() {
        propagate_scalars(body, tables);
    }
}

fn strengthen_copies(
    body: &mut Body,
    cleanups: &[CleanupPlan],
    unwound: &[Reg],
    live_out: &[Vec<bool>],
) {
    let retained = RetainedRegisters {
        params: body.param_count(),
        cells: &body.cells,
        shadows: &body.shadows,
        cleanup_slots: body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Cleanup(_, cleanup) => Some(&cleanups[*cleanup as usize].entries),
                _ => None,
            })
            .flatten()
            .map(|drop| drop.slot)
            .collect(),
        unwound,
        // A callee's borrowed parameter reads the root while the borrow is live.
        borrowed_roots: borrowed_roots(&body.code).collect(),
        borrowed_values: borrowed_values(&body.code, body.registers as usize),
    };
    for (pc, op) in body.code.iter_mut().enumerate() {
        #[cfg(debug_assertions)]
        let before = *op;
        *op = strengthen_copy(*op, &live_out[pc], &retained);
        #[cfg(debug_assertions)]
        assert!(
            invariants::is_safe_rewrite(before, *op),
            "ownership strengthening relation"
        );
    }
}

fn strengthen_copy(op: Op, live: &[bool], retained: &RetainedRegisters<'_>) -> Op {
    match op {
        Op::Assign(dst, source) if retained.dead_copy(source, live).is_some() => {
            Op::Assign(dst, as_move(source))
        }
        Op::Load(dst, source) if retained.load_moves(source, live) => {
            Op::Load(dst, as_move(source))
        }
        Op::Store(target @ Place { path: 0, .. }, source)
            if retained
                .dead_copy(source, live)
                .is_some_and(|src| root_local(target.root) != Some(src)) =>
        {
            Op::Store(target, as_move(source))
        }
        Op::WritePath(target, source) if retained.dead_copy(source, live).is_some() => {
            Op::WritePath(target, as_move(source))
        }
        Op::Some(dst, source) if retained.dead_copy(source, live).is_some() => {
            Op::Some(dst, as_move(source))
        }
        other => other,
    }
}

fn as_move(source: Operand) -> Operand {
    Operand {
        mode: OperandMode::Move,
        ..source
    }
}
