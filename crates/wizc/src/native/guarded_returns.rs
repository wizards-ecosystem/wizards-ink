use crate::check::types::EnumId;
use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, local_operand, local_place};

use crate::interp::value::{BLOCK_ENUM, Block};

use super::NativeValue;

#[derive(Clone, Copy)]
enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    /// The process's block of a field-less variant, at its address.
    FieldlessBlock(i64),
    Predicate(DirectPredicate),
}

#[derive(Clone)]
struct GuardedPath {
    pc: usize,
    registers: Vec<DirectAbstract>,
    conditions: Vec<DirectCondition>,
    /// Each parameter's drops along the path, in the order the callee makes them.
    dropped: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DirectPredicate {
    ScalarEq {
        param: u32,
        value: NativeValue,
    },
    Variant {
        param: u32,
        id: EnumId,
        variant: u32,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DirectConstant {
    Scalar(NativeValue),
    FieldlessBlock(i64),
}

#[derive(Clone, PartialEq)]
pub(super) struct DirectGuardedReturn {
    pub(super) conditions: Vec<DirectCondition>,
    path_conditions: Vec<DirectCondition>,
    pub(super) result: DirectConstant,
    /// The parameters in the order the callee frees them: a drop on the path, else its frame's
    /// registers in rising order at the return, each freed at its last drop.
    pub(super) releases: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DirectCondition {
    branch: usize,
    pub(super) predicate: DirectPredicate,
    pub(super) expected: bool,
}

pub(super) fn direct_guarded_returns(body: &Body, program: &Program) -> Vec<DirectGuardedReturn> {
    let mut registers = vec![DirectAbstract::Unknown; body.registers as usize];
    for param in 0..body.param_count() {
        registers[param as usize] = DirectAbstract::Param(param);
    }
    let mut pending = vec![GuardedPath {
        pc: 0,
        registers,
        conditions: Vec::new(),
        dropped: Vec::new(),
    }];
    let mut summaries = Vec::new();
    let mut transitions = 0;
    let transition_limit = body.code.len().saturating_mul(32).max(32);
    while let Some(mut state) = pending.pop() {
        while let Some(op) = body.code.get(state.pc).copied() {
            transitions += 1;
            if transitions > transition_limit || state.conditions.len() > 3 {
                break;
            }
            let next = state.pc + 1;
            match op {
                Op::Jump(target) => {
                    state.pc = target as usize;
                    continue;
                }
                Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
                    let DirectAbstract::Predicate(predicate) = state.registers[reg as usize] else {
                        break;
                    };
                    let taken_value = matches!(op, Op::JumpIfTrue(..));
                    let mut taken = state.clone();
                    taken.pc = target as usize;
                    taken.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: taken_value,
                    });
                    pending.push(taken);
                    state.conditions.push(DirectCondition {
                        branch: state.pc,
                        predicate,
                        expected: !taken_value,
                    });
                }
                Op::Return(reg) => {
                    let releases = frees(state.dropped, &state.registers);
                    if let Some(summary) =
                        guarded_summary(state.registers[reg as usize], state.conditions, releases)
                        && !summaries.contains(&summary)
                    {
                        summaries.push(summary);
                    }
                    break;
                }
                _ => {
                    if !interpret_constant_op(&mut state, op, program) {
                        break;
                    }
                }
            }
            state.pc = next;
        }
    }
    summaries
}

/// The order parameters are freed in when the frame returns: each at its last drop, the path's
/// drops first and then the frame's registers as they are cleared, lowest first.
fn frees(mut drops: Vec<u32>, registers: &[DirectAbstract]) -> Vec<u32> {
    drops.extend(registers.iter().filter_map(|held| match held {
        DirectAbstract::Param(param) => Some(*param),
        _ => None,
    }));
    let mut order: Vec<u32> = Vec::new();
    for (at, param) in drops.iter().enumerate() {
        if !drops[at + 1..].contains(param) {
            order.push(*param);
        }
    }
    order
}

fn guarded_summary(
    value: DirectAbstract,
    mut conditions: Vec<DirectCondition>,
    releases: Vec<u32>,
) -> Option<DirectGuardedReturn> {
    let result = match value {
        DirectAbstract::Scalar(value) => DirectConstant::Scalar(value),
        DirectAbstract::FieldlessBlock(raw) => DirectConstant::FieldlessBlock(raw),
        _ => return None,
    };
    let path_conditions = conditions.clone();
    let positive_variants = conditions
        .iter()
        .filter_map(
            |condition| match (&condition.predicate, condition.expected) {
                (DirectPredicate::Variant { param, id, variant }, true) => {
                    Some((*param, *id, *variant))
                }
                _ => None,
            },
        )
        .collect::<Vec<_>>();
    conditions.retain(|condition| condition.expected || !implied_by(condition, &positive_variants));
    let summary = DirectGuardedReturn {
        conditions,
        path_conditions,
        result,
        releases,
    };
    let safe_negative_variants = summary.conditions.iter().all(|condition| {
        condition.expected
            || !matches!(condition.predicate, DirectPredicate::Variant { .. })
            || summary
                .conditions
                .iter()
                .any(|positive| positive.expected && same_variant_param(condition, positive))
    });
    safe_negative_variants.then_some(summary)
}

fn interpret_constant_op(state: &mut GuardedPath, op: Op, program: &Program) -> bool {
    let overwritten = match op {
        Op::Store(local_place!(dst), _) | Op::Release(dst) => Some(dst),
        op => op.assigned_reg(),
    };
    if let Some(dst) = overwritten
        && let DirectAbstract::Param(param) = state.registers[dst as usize]
        && !matches!(op, Op::Assign(_, local_operand!(src, _)) | Op::Load(_, local_operand!(src, _)) | Op::Store(_, local_operand!(src, _)) if src == dst)
    {
        state.dropped.push(param);
    }
    match op {
        Op::Int(dst, value) => {
            state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Int(value));
        }
        Op::Bool(dst, value) => {
            state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Bool(value));
        }
        Op::Unit(dst) => {
            state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Unit);
        }
        Op::VariantRef(dst, id, variant) if program.enum_variant_arity(id, variant) == Some(0) => {
            state.registers[dst as usize] =
                DirectAbstract::FieldlessBlock(Block::fieldless_raw(BLOCK_ENUM, id.0, variant));
        }
        Op::Assign(dst, local_operand!(src, OperandMode::Copy))
        | Op::Load(dst, local_operand!(src, OperandMode::Copy))
        | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy)) => {
            state.registers[dst as usize] = state.registers[src as usize];
        }
        Op::Assign(dst, local_operand!(src, OperandMode::Move))
        | Op::Load(dst, local_operand!(src, OperandMode::Move))
        | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
            let value =
                std::mem::replace(&mut state.registers[src as usize], DirectAbstract::Unknown);
            state.registers[dst as usize] = value;
        }
        Op::Eq(dst, left, right) => {
            state.registers[dst as usize] = scalar_eq(
                state.registers[left as usize],
                state.registers[right as usize],
            )
            .map_or(DirectAbstract::Unknown, DirectAbstract::Predicate);
        }
        Op::IsVariant(dst, src, id, variant) => {
            state.registers[dst as usize] = match state.registers[src as usize] {
                DirectAbstract::Param(param) => {
                    DirectAbstract::Predicate(DirectPredicate::Variant { param, id, variant })
                }
                _ => DirectAbstract::Unknown,
            };
        }
        Op::Release(reg) => {
            state.registers[reg as usize] = DirectAbstract::Unknown;
        }
        _ => return false,
    }
    true
}

fn implied_by(condition: &DirectCondition, positive_variants: &[(u32, EnumId, u32)]) -> bool {
    let DirectPredicate::Variant { param, id, variant } = &condition.predicate else {
        return false;
    };
    positive_variants
        .iter()
        .any(|(positive_param, positive_id, positive_variant)| {
            param == positive_param && id == positive_id && variant != positive_variant
        })
}

fn same_variant_param(condition: &DirectCondition, other: &DirectCondition) -> bool {
    matches!(
        (&condition.predicate, &other.predicate),
        (
            DirectPredicate::Variant { param, .. },
            DirectPredicate::Variant { param: other, .. }
        ) if param == other
    )
}

fn scalar_eq(left: DirectAbstract, right: DirectAbstract) -> Option<DirectPredicate> {
    match (left, right) {
        (DirectAbstract::Param(param), DirectAbstract::Scalar(value))
        | (DirectAbstract::Scalar(value), DirectAbstract::Param(param)) => {
            Some(DirectPredicate::ScalarEq { param, value })
        }
        _ => None,
    }
}
