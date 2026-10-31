use std::collections::HashSet;

use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, Operand, Place, Reg, Root};

use super::ScalarKind;
use super::dataflow::{entry_reaches_without_write, reaching_writes, unique_reaching_assignment};

#[cfg(test)]
mod tests;

type Query = (usize, Reg);

struct ScalarFrame {
    query: Query,
    definitions: std::vec::IntoIter<(usize, Op)>,
    found: Option<ScalarKind>,
}

enum ScalarStep {
    Enter(Query),
    Definitions(ScalarFrame),
    Merge(ScalarFrame),
}

/// The register a copy writes and the one it reads. The compiler types the
/// destination by the latest write to the source in program order.
pub(super) fn copied_register(op: Op) -> Option<(Reg, Reg)> {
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
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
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
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => Some((dst, src)),
        _ => None,
    }
}

/// Each register's lifetime scalar kind as native code relies on it: the
/// compiler's register-wide type, dropped where a copy's source is not proven
/// to hold that kind at the copy, since the latest write in program order
/// proves nothing where branches join (ADR-0107).
pub(super) fn register_kinds(body: &Body, program: &Program) -> Vec<Option<ScalarKind>> {
    let mut kinds: Vec<_> = body
        .scalar_types
        .iter()
        .map(|kind| kind.map(ScalarKind::from))
        .collect();
    loop {
        let mut dropped = false;
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some((dst, src)) = copied_register(op) else {
                continue;
            };
            let Some(kind) = kinds[dst as usize] else {
                continue;
            };
            if kinds[src as usize] != Some(kind)
                && scalar_kind_at(body, program, &kinds, pc, src) != Some(kind)
            {
                kinds[dst as usize] = None;
                dropped = true;
            }
        }
        if !dropped {
            #[cfg(debug_assertions)]
            assert!(
                super::invariants::preparation(body, &kinds),
                "native preparation annotations"
            );
            return kinds;
        }
    }
}

/// The scalar kind `reg` holds before `before`, from the writes that reach it or
/// from `kinds`, register-wide kinds that `register_kinds` checked. A reaching
/// write that does not assign `reg`, such as a consuming move or a writeback,
/// proves nothing.
pub(super) fn scalar_kind_at(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    before: usize,
    reg: Reg,
) -> Option<ScalarKind> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.scalar");
    let mut visiting = HashSet::new();
    let mut pending = vec![ScalarStep::Enter((before, reg))];
    let mut result = None;
    while let Some(step) = pending.pop() {
        match step {
            ScalarStep::Enter(query @ (before, reg)) => {
                let shape_changes = body.code.iter().copied().any(|op| {
                    matches!(op, Op::VariantRef(dst, _, _)
                        | Op::Call(dst, _, _, _, _) if dst == reg)
                        || matches!(op, Op::Load(dst, Operand { place: Place { path, .. }, .. }) if dst == reg && path != 0)
                });
                if !shape_changes && let Some(kind) = kinds[reg as usize] {
                    result = Some(kind);
                    continue;
                }
                if !visiting.insert(query) {
                    return None;
                }
                let definitions = reaching_writes(body, program, before, reg).into_iter();
                let found = if entry_reaches_without_write(body, program, before, reg) {
                    if reg >= body.param_count() {
                        return None;
                    }
                    Some(body.scalar_types[reg as usize]?.into())
                } else {
                    None
                };
                pending.push(ScalarStep::Definitions(ScalarFrame {
                    query,
                    definitions,
                    found,
                }));
            }
            ScalarStep::Definitions(mut frame) => {
                let Some((at, op)) = frame.definitions.next() else {
                    visiting.remove(&frame.query);
                    result = frame.found;
                    continue;
                };
                if op.assigned_reg() != Some(frame.query.1) {
                    return None;
                }
                pending.push(ScalarStep::Merge(frame));
                result = if let Some(kind) = body.scalar_results[at] {
                    Some(kind.into())
                } else if let Some((_, src)) = copied_register(op) {
                    pending.push(ScalarStep::Enter((at, src)));
                    None
                } else {
                    match op {
                        Op::Int(..)
                        | Op::AddInt(..)
                        | Op::SubInt(..)
                        | Op::MulInt(..)
                        | Op::DivInt(..)
                        | Op::RemInt(..)
                        | Op::AddIntImm(..)
                        | Op::SubIntImm(..)
                        | Op::MulIntImm(..)
                        | Op::DivIntImm(..)
                        | Op::RemIntImm(..)
                        | Op::NegInt(..)
                        | Op::IncrementInt(..)
                        | Op::IterLen(..) => Some(ScalarKind::Int),
                        Op::Float(..)
                        | Op::AddFloat(..)
                        | Op::SubFloat(..)
                        | Op::MulFloat(..)
                        | Op::DivFloat(..)
                        | Op::RemFloat(..)
                        | Op::NegFloat(..) => Some(ScalarKind::Float),
                        Op::Bool(..)
                        | Op::Not(..)
                        | Op::Eq(..)
                        | Op::Ne(..)
                        | Op::Lt(..)
                        | Op::Le(..)
                        | Op::Gt(..)
                        | Op::Ge(..)
                        | Op::IsVariant(..) => Some(ScalarKind::Bool),
                        Op::Unit(..) => Some(ScalarKind::Unit),
                        _ => return None,
                    }
                };
            }
            ScalarStep::Merge(mut frame) => {
                let kind = result?;
                if frame.found.is_some_and(|existing| existing != kind) {
                    return None;
                }
                frame.found = Some(kind);
                pending.push(ScalarStep::Definitions(frame));
            }
        }
    }
    result
}

pub(super) fn borrowed_list_origin(
    body: &Body,
    program: &Program,
    mut before: usize,
    mut reg: Reg,
) -> Option<(usize, Reg)> {
    #[cfg(feature = "stack-profile")]
    crate::stack_profile::sample("native.proof.borrowed-list");
    let mut visiting = HashSet::new();
    loop {
        if !visiting.insert((before, reg)) {
            return None;
        }
        let (at, op) = unique_reaching_assignment(body, program, before, reg)?;
        match op {
            Op::Load(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(owner),
                            path: 0,
                        },
                    mode: OperandMode::Borrow,
                },
            ) => return Some((at, owner)),
            Op::Assign(
                _,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy | OperandMode::Move,
                },
            ) => {
                before = at;
                reg = src;
            }
            _ => return None,
        }
    }
}
