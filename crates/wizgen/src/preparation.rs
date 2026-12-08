use std::collections::HashSet;

use wizir::code::Program;
use wizir::code::{Body, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::ScalarType;
use super::dataflow::{entry_reaches_without_write, reaching_writes, unique_reaching_assignment};

type Query = (usize, Reg);

struct ScalarFrame {
    query: Query,
    definitions: std::vec::IntoIter<(usize, Op)>,
    found: Option<ScalarType>,
}

enum ScalarStep {
    Enter(Query),
    Definitions(ScalarFrame),
    Merge(ScalarFrame),
}

/// The scalar kind `reg` holds before `before`; a reaching write that does not assign `reg` proves nothing.
pub(super) fn scalar_kind_at(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarType>],
    before: usize,
    reg: Reg,
) -> Option<ScalarType> {
    let mut visiting = HashSet::new();
    let mut pending = vec![ScalarStep::Enter((before, reg))];
    let mut result = None;
    while let Some(step) = pending.pop() {
        match step {
            ScalarStep::Enter(query @ (before, reg)) => {
                if !shape_changes(body, reg)
                    && let Some(kind) = kinds[reg as usize]
                {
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
                    Some(body.typing.kind(reg)?)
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
                let Some((pc, op)) = frame.definitions.next() else {
                    visiting.remove(&frame.query);
                    result = frame.found;
                    continue;
                };
                if op.assigned_reg() != Some(frame.query.1) {
                    return None;
                }
                pending.push(ScalarStep::Merge(frame));
                result = if let Some(kind) = body.typing.result_kind(pc) {
                    Some(kind)
                } else if let Some((_, src)) = copied_register(op) {
                    pending.push(ScalarStep::Enter((pc, src)));
                    None
                } else {
                    Some(produced_kind(op)?)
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
    let mut visiting = HashSet::new();
    loop {
        if !visiting.insert((before, reg)) {
            return None;
        }
        let (pc, op) = unique_reaching_assignment(body, program, before, reg)?;
        match op {
            Op::Load(_, local_operand!(owner, OperandMode::Borrow)) => return Some((pc, owner)),
            Op::Assign(_, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
                before = pc;
                reg = src;
            }
            _ => return None,
        }
    }
}

/// The register a copy writes and the one it reads.
fn copied_register(op: Op) -> Option<(Reg, Reg)> {
    match op {
        Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
        | Op::Load(
            dst,
            local_operand!(
                src,
                OperandMode::Copy | OperandMode::Borrow | OperandMode::Move
            ),
        )
        | Op::Store(
            local_place!(dst),
            local_operand!(src, OperandMode::Copy | OperandMode::Move),
        ) => Some((dst, src)),
        _ => None,
    }
}

fn shape_changes(body: &Body, reg: Reg) -> bool {
    body.code.iter().any(|op| match *op {
        Op::VariantRef(dst, _, _) | Op::Call(dst, _, _, _, _) => dst == reg,
        Op::Load(dst, operand) => dst == reg && operand.place.path != 0,
        _ => false,
    })
}

fn produced_kind(op: Op) -> Option<ScalarType> {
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
        | Op::IterLen(..) => Some(ScalarType::Int),
        Op::Float(..)
        | Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::RemFloat(..)
        | Op::NegFloat(..) => Some(ScalarType::Float),
        Op::Bool(..)
        | Op::Not(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::Lt(..)
        | Op::Le(..)
        | Op::Gt(..)
        | Op::Ge(..)
        | Op::IsVariant(..) => Some(ScalarType::Bool),
        Op::Unit(..) => Some(ScalarType::Unit),
        _ => None,
    }
}
