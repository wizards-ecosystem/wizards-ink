use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Operand, Place, Reg, Root};

use super::dataflow::{kills, op_successors};
use super::eligibility::list_index;
use super::preparation::borrowed_list_origin;
use super::regions::loop_regions;
use super::registers::native_regs;
use super::sign::SignFacts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListGuard {
    pub(super) owner: Reg,
    pub(super) minimum_len: u64,
}

/// The unchecked list accesses of a body and the guards that license them.
/// A loop region is a strongly connected component of the body; native code
/// runs a region's guards wherever it enters the region.
pub(super) struct ListGuards {
    pub(super) regions: Vec<usize>,
    /// Indexed by region.
    pub(super) guards: Vec<Vec<ListGuard>>,
    /// The owner whose guard licenses the unchecked access at each instruction.
    pub(super) lists: Vec<Option<Reg>>,
    /// Borrows that feed an unchecked read.
    pub(super) borrows: Vec<bool>,
}

/// Whether `op` may leave `owner` other than the unique integer list its guard
/// checked. A borrow, a place check and an element store through a list index
/// keep the guard; any other instruction naming the owner ends it.
pub(super) fn invalidates_list_root(op: Op, owner: Reg, program: &Program) -> bool {
    match op {
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) if src == owner => dst == owner,
        Op::CheckPlace(..) => false,
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) if root == owner => {
            value == owner || list_index(program, path).is_none_or(|index| index == owner)
        }
        _ => kills(op, program).contains(&owner) || native_regs(op, program).contains(&owner),
    }
}

/// An access skips its checks only inside a loop region where no native
/// instruction invalidates its owner; instructions the VM runs leave native
/// code, which comes back only through a guarded entry.
pub(super) fn native_list_guards(
    body: &Body,
    program: &Program,
    native: &[bool],
    sign: &SignFacts,
) -> ListGuards {
    let len = body.code.len();
    let regions = loop_regions(body);
    let mut members = vec![0_usize; len];
    for &region in &regions {
        members[region] += 1;
    }
    let mut guards = vec![Vec::<ListGuard>::new(); len];
    let mut lists = vec![None; len];
    let mut borrows = vec![false; len];
    for (pc, op) in body.code.iter().copied().enumerate() {
        if !native[pc] {
            continue;
        }
        let (owner, path, borrow) = match op {
            Op::ReadPath(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path,
                        },
                    mode: OperandMode::Copy,
                },
            ) => {
                let Some((at, owner)) = borrowed_list_origin(body, program, pc, src) else {
                    continue;
                };
                (owner, path, Some(at))
            }
            Op::WritePath(
                Place {
                    root: Root::Local(owner),
                    path,
                },
                Operand {
                    place:
                        Place {
                            root: Root::Local(_),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) => (owner, path, None),
            _ => continue,
        };
        let region = regions[pc];
        if members[region] < 2 || borrow.is_some_and(|at| regions[at] != region) {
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
        let invalidated = body.code.iter().enumerate().any(|(at, candidate)| {
            regions[at] == region && native[at] && invalidates_list_root(*candidate, owner, program)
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
        if let Some(at) = borrow {
            borrows[at] = true;
        }
    }
    ListGuards {
        regions,
        guards,
        lists,
        borrows,
    }
}

/// Where native execution can resume: an entry, the continuation of a native
/// call or spawn, and the target of a native jump.
pub(super) fn native_resume_points(body: &Body, native: &[bool], entries: &[bool]) -> Vec<bool> {
    let mut resumable = entries.to_vec();
    for (pc, op) in body.code.iter().enumerate() {
        if native[pc]
            && matches!(
                op,
                Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0)
            )
        {
            resumable[pc] = true;
        }
        if native[pc]
            && matches!(
                op,
                Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) | Op::Spawn(..)
            )
            && let Some(continuation) = resumable.get_mut(pc + 1)
        {
            *continuation = true;
        }
        if native[pc]
            && let Op::Jump(target) | Op::IncrementInt(_, target) = *op
            && let Some(target) = resumable.get_mut(target as usize)
        {
            *target = true;
        }
    }
    resumable
}

/// The instructions where native code enters a guarded loop region: a resume
/// point inside it, or the target of a native edge from outside it.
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

#[cfg(test)]
pub(super) mod tests;
