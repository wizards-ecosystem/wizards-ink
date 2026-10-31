use crate::vm::code::{
    Body, BodyId, Callee, DictionaryCallDecl, Mode as OperandMode, Op, Operand, OwnershipClass,
    Place, Reg, Root, Writeback, resume_plan,
};
#[cfg(debug_assertions)]
use crate::vm::memory::invariants;

use super::Tables;
use super::liveness::{Flow, body_flows, use_path, use_root};
use super::releases::{consumes, in_range};

pub(super) struct CallBorrows<'pass> {
    pub(super) flows: &'pass [Flow],
    pub(super) live_out: &'pass [Vec<bool>],
    pub(super) writebacks: &'pass [Vec<Writeback>],
    pub(super) fns: &'pass [BodyId],
    pub(super) dictionary_calls: &'pass [DictionaryCallDecl],
    pub(super) borrowable: &'pass [Vec<bool>],
}

impl CallBorrows<'_> {
    fn reaches_borrowing_call(
        &self,
        body: &Body,
        entries: &[bool],
        load: usize,
        owner: Reg,
        mut value: Reg,
    ) -> bool {
        for (pc, &op) in body.code.iter().enumerate().skip(load + 1) {
            let flow = &self.flows[pc];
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
                return false;
            }
            if let Op::Call(
                _,
                target @ (Callee::Fn(_) | Callee::Dictionary(_)),
                start,
                count,
                plan,
            ) = op
            {
                let window = (start, count);
                return self.call_borrows(pc, target, window, plan, owner, value);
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
                return false;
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
                        && !self.live_out[pc][value as usize]
                        && !body.cells.contains(&dst) =>
                    {
                        value = dst;
                    }
                    _ => return false,
                }
            } else if flow.defs.contains(&value) {
                return false;
            }
        }
        false
    }

    fn call_borrows(
        &self,
        pc: usize,
        target: Callee,
        (start, count): (Reg, u32),
        plan: u32,
        owner: Reg,
        value: Reg,
    ) -> bool {
        let (callee, erased_borrowable) = match target {
            Callee::Fn(id) => (id, true),
            Callee::Dictionary(index) => {
                let declaration = &self.dictionary_calls[index as usize];
                let compatible = in_range(value, start, count)
                    && declaration.params[(value - start) as usize].ownership
                        != OwnershipClass::Linear;
                (declaration.function, compatible)
            }
            _ => unreachable!("a named call target"),
        };
        erased_borrowable
            && in_range(value, start, count)
            && self.borrowable[self.fns[callee.0 as usize].0 as usize][(value - start) as usize]
            && !in_range(owner, start, count)
            && !self.live_out[pc][value as usize]
            && !self.writebacks[plan as usize]
                .iter()
                .any(|writeback| start + writeback.param == value)
    }
}

// A trapping instruction hands these to its plan, however dead normal flow makes them look.
pub(super) fn plan_owned_registers(tables: Tables<'_>, body: &Body) -> Vec<Reg> {
    let Tables {
        paths,
        cleanups,
        writebacks,
        ..
    } = tables;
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

pub(super) fn borrow_call_arguments(
    body: &mut Body,
    load_classes: &[OwnershipClass],
    borrows: &CallBorrows<'_>,
) {
    let entries = branch_entries(&body.code);
    for (load, class) in load_classes.iter().enumerate().take(body.code.len()) {
        let Some((value, owner)) = copy_of_whole_local(body.code[load]) else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) || *class == OwnershipClass::Linear {
            continue;
        }
        if borrows.reaches_borrowing_call(body, &entries, load, owner, value) {
            #[cfg(debug_assertions)]
            let before = body.code[load];
            body.code[load] = borrowing_load(value, owner);
            #[cfg(debug_assertions)]
            assert!(
                invariants::rewrite(before, body.code[load]),
                "argument borrowing relation"
            );
        }
    }
}

pub(super) fn borrow_projection_bases(body: &mut Body, tables: Tables<'_>, live_out: &[Vec<bool>]) {
    let flows = body_flows(body, tables);
    let entries = branch_entries(&body.code);
    for load in 0..body.code.len() {
        let Some((value, owner)) = copy_of_whole_local(body.code[load]) else {
            continue;
        };
        if value == owner || body.cells.contains(&owner) {
            continue;
        }
        for (consumer, flow) in flows.iter().enumerate().skip(load + 1) {
            let op = body.code[consumer];
            if entries[consumer]
                || flow.defs.contains(&value)
                || ends_owner_scan(op, flow, owner, tables)
            {
                break;
            }
            if !flow.uses.contains(&value) {
                continue;
            }
            if !live_out[consumer][value as usize] && projects_from(op, value) {
                #[cfg(debug_assertions)]
                let before = body.code[load];
                body.code[load] = borrowing_load(value, owner);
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

fn copy_of_whole_local(op: Op) -> Option<(Reg, Reg)> {
    match op {
        Op::Load(
            value,
            Operand {
                place:
                    Place {
                        root: Root::Local(owner),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => Some((value, owner)),
        _ => None,
    }
}

fn borrowing_load(value: Reg, owner: Reg) -> Op {
    Op::Load(
        value,
        Operand {
            place: Place {
                root: Root::Local(owner),
                path: 0,
            },
            mode: OperandMode::Borrow,
        },
    )
}

fn ends_owner_scan(op: Op, flow: &Flow, owner: Reg, tables: Tables<'_>) -> bool {
    matches!(
        op,
        Op::Jump(_)
            | Op::JumpIfFalse(_, _)
            | Op::JumpIfTrue(_, _)
            | Op::JumpIfIntGe(_, _, _)
            | Op::IncrementInt(_, _)
            | Op::Return(_)
    ) || flow.defs.contains(&owner)
        || consumes(op, owner, tables.captures)
        || matches!(op, Op::IterElem(_, Operand { place: Place { root: Root::Local(src), path: 0 }, mode: OperandMode::Move }, _) if src == owner)
        || matches!(op, Op::Cleanup(_, plan)
            if tables.cleanups[plan as usize].entries.iter().any(|drop| drop.slot == owner))
}

fn projects_from(op: Op, value: Reg) -> bool {
    matches!(
        op,
        Op::ReadPath(_, Operand { place: Place { root: Root::Local(src), path: _ }, mode: OperandMode::Copy | OperandMode::Move })
            if src == value
    )
}
