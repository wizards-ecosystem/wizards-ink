use wizir::code::Program;
use wizir::code::{Body, Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::dataflow::{kills, op_successors};
use super::eligibility::list_index;
use super::preparation::borrowed_list_origin;
use super::regions::loop_regions;
use super::registers::native_regs;
use super::sign::SignFacts;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ListGuard {
    pub(super) owner: Reg,
    pub(super) minimum_len: u64,
}

/// The unchecked list accesses of a body and the loop-region guards that license them.
/// Native code runs a region's guards wherever it enters the region.
pub(super) struct ListGuards {
    pub(super) regions: Vec<usize>,
    /// Indexed by region.
    pub(super) guards: Vec<Vec<ListGuard>>,
    /// The owner whose guard licenses the unchecked access at each instruction.
    pub(super) lists: Vec<Option<Reg>>,
    /// Borrows that feed an unchecked read.
    pub(super) borrows: Vec<bool>,
}

impl ListGuards {
    /// Keep the checked fast and slow paths at each access.
    pub(super) fn checked(body: &Body) -> Self {
        let len = body.code.len();
        Self {
            regions: loop_regions(body),
            guards: vec![Vec::new(); len],
            lists: vec![None; len],
            borrows: vec![false; len],
        }
    }
}

/// An access skips its checks only inside a loop region where no native instruction invalidates its owner;
/// instructions the VM runs leave native code, which comes back only through a guarded entry.
pub(super) fn native_list_guards(
    body: &Body,
    program: &Program,
    native: &[bool],
    sign: &SignFacts,
) -> ListGuards {
    let len = body.code.len();
    let mut result = ListGuards::checked(body);
    let ListGuards {
        regions,
        guards,
        lists,
        borrows,
    } = &mut result;
    let mut members = vec![0_usize; len];
    for &region in regions.iter() {
        members[region] += 1;
    }
    for (pc, op) in body.code.iter().copied().enumerate() {
        if !native[pc] {
            continue;
        }
        let (owner, path, borrow) = match op {
            Op::ReadPath(_, local_operand!(src, path, OperandMode::Copy)) => {
                let Some((borrow_pc, owner)) = borrowed_list_origin(body, program, pc, src) else {
                    continue;
                };
                (owner, path, Some(borrow_pc))
            }
            Op::WritePath(local_place!(owner, path), local_operand!(_, OperandMode::Move)) => {
                (owner, path, None)
            }
            _ => continue,
        };
        let region = regions[pc];
        if members[region] < 2 || borrow.is_some_and(|borrow_pc| regions[borrow_pc] != region) {
            continue;
        }
        let Some(index) = list_index(program, path) else {
            continue;
        };
        let Some(minimum_len) = sign
            .upper_bound_at(pc, index)
            .and_then(|maximum| maximum.checked_add(1))
        else {
            continue;
        };
        let invalidated = body.code.iter().enumerate().any(|(other_pc, candidate)| {
            regions[other_pc] == region
                && native[other_pc]
                && invalidates_list_root(*candidate, owner, program)
        });
        if invalidated {
            continue;
        }
        if let Some(guard) = guards[region].iter_mut().find(|guard| guard.owner == owner) {
            guard.minimum_len = guard.minimum_len.max(minimum_len);
        } else {
            guards[region].push(ListGuard { owner, minimum_len });
        }
        lists[pc] = Some(owner);
        if let Some(borrow_pc) = borrow {
            borrows[borrow_pc] = true;
        }
    }
    result
}

/// Whether `op` may leave `owner` other than the unique integer list its guard checked.
pub(super) fn invalidates_list_root(op: Op, owner: Reg, program: &Program) -> bool {
    match op {
        Op::Load(dst, local_operand!(src, OperandMode::Borrow)) if src == owner => dst == owner,
        Op::CheckPlace(..) => false,
        Op::WritePath(local_place!(root, path), local_operand!(value, OperandMode::Move))
            if root == owner =>
        {
            value == owner || list_index(program, path).is_none_or(|index| index == owner)
        }
        _ => kills(op, program).contains(&owner) || native_regs(op, program).contains(&owner),
    }
}

/// Where native execution can resume: entries, continuations of native calls and spawns, native jump targets.
pub(super) fn native_resume_points(body: &Body, native: &[bool], entries: &[bool]) -> Vec<bool> {
    let mut resumable = entries.to_vec();
    for (pc, op) in body.code.iter().enumerate() {
        if !native[pc] {
            continue;
        }
        let call = matches!(
            op,
            Op::Call(
                _,
                Callee::Fn(_) | Callee::Dictionary(_) | Callee::Value(_) | Callee::Bound(..),
                _,
                _,
                _
            ) | Op::CallDefault(..)
                | Op::ConstRef(..)
        );
        if call {
            resumable[pc] = true;
        }
        if (call || matches!(op, Op::Spawn(..)))
            && let Some(continuation) = resumable.get_mut(pc + 1)
        {
            *continuation = true;
        }
        if let Op::Jump(target) | Op::BackEdge(target) | Op::IncrementInt(_, target) = *op
            && let Some(target) = resumable.get_mut(target as usize)
        {
            *target = true;
        }
    }
    resumable
}

/// Where native code enters a guarded loop region: a resume point inside it or a native edge from outside it.
pub(super) fn guarded_loop_entries(
    body: &Body,
    native: &[bool],
    resumable: &[bool],
    list_guards: &ListGuards,
) -> Vec<bool> {
    let ListGuards {
        regions, guards, ..
    } = list_guards;
    let guarded = |pc: usize| !guards[regions[pc]].is_empty();
    let mut entries: Vec<_> = resumable
        .iter()
        .enumerate()
        .map(|(pc, resumable)| *resumable && guarded(pc))
        .collect();
    for pc in (0..body.code.len()).filter(|pc| native[*pc]) {
        for successor in op_successors(body, pc) {
            if successor < entries.len() && regions[successor] != regions[pc] && guarded(successor)
            {
                entries[successor] = true;
            }
        }
    }
    entries
}
