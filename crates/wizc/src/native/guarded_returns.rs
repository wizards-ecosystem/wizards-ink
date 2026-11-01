use crate::check::types::EnumId;
use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, local_operand, local_place};

use super::NativeValue;
use super::aggregates::{PackedKind, TreeAggregate, TreeSchema};

#[derive(Clone, Copy)]
enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    EmptyTree(u32),
    Predicate(DirectPredicate),
}

#[derive(Clone)]
struct GuardedPath {
    pc: usize,
    registers: Vec<DirectAbstract>,
    conditions: Vec<DirectCondition>,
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
    EmptyTree(u32),
}

#[derive(Clone, PartialEq)]
pub(super) struct DirectGuardedReturn {
    pub(super) conditions: Vec<DirectCondition>,
    path_conditions: Vec<DirectCondition>,
    pub(super) result: DirectConstant,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DirectCondition {
    branch: usize,
    pub(super) predicate: DirectPredicate,
    pub(super) expected: bool,
}

pub(super) fn direct_guarded_returns(
    body: &Body,
    program: &Program,
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
) -> Vec<DirectGuardedReturn> {
    let mut registers = vec![DirectAbstract::Unknown; body.registers as usize];
    for param in 0..body.param_count() {
        registers[param as usize] = DirectAbstract::Param(param);
    }
    let mut pending = vec![GuardedPath {
        pc: 0,
        registers,
        conditions: Vec::new(),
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
                    if let Some(summary) =
                        guarded_summary(state.registers[reg as usize], state.conditions)
                        && !summaries.contains(&summary)
                    {
                        summaries.push(summary);
                    }
                    break;
                }
                _ => {
                    if !interpret_constant_op(&mut state, op, program, schemas, schema_tags) {
                        break;
                    }
                }
            }
            state.pc = next;
        }
    }
    summaries
}

fn guarded_summary(
    value: DirectAbstract,
    mut conditions: Vec<DirectCondition>,
) -> Option<DirectGuardedReturn> {
    let result = match value {
        DirectAbstract::Scalar(value) => DirectConstant::Scalar(value),
        DirectAbstract::EmptyTree(schema) => DirectConstant::EmptyTree(schema),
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

fn interpret_constant_op(
    state: &mut GuardedPath,
    op: Op,
    program: &Program,
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
) -> bool {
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
            let schema = TreeAggregate::simple_schema(
                schemas,
                schema_tags,
                PackedKind::Enum(id, variant),
                &[],
            )
            .expect("zero-field enum has a tree schema");
            state.registers[dst as usize] = DirectAbstract::EmptyTree(schema);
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
