use crate::vm::code::{
    Body, Callee, CaptureSrc, CleanupPlan, Mode as OperandMode, Op, Operand, OwnershipClass, Place,
    Proj, Reg, Root, Writeback, resume_plan,
};
#[cfg(debug_assertions)]
use crate::vm::memory::invariants;

use super::Flow;
use super::liveness::{flow, use_path, use_root};
use super::releases::{consumes, in_range};

/// The registers a body's plans own: the entries and retiring argument of
/// every instruction's plan, of each pending-call plan's resume plan, and of
/// each writeback's return plan. A trapping instruction hands them to its
/// plan, so they stay in use however dead normal flow makes them look.
pub(super) fn plan_owned_registers(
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

pub(super) fn borrow_call_arguments(
    body: &mut Body,
    flows: &[Flow],
    live_out: &[Vec<bool>],
    writebacks: &[Vec<Writeback>],
    load_classes: &[OwnershipClass],
    named_calls: (
        &[crate::vm::code::BodyId],
        &[crate::vm::code::DictionaryCallDecl],
    ),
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

pub(super) fn borrow_projection_bases(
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

pub(super) fn branch_entries(code: &[Op]) -> Vec<bool> {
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
