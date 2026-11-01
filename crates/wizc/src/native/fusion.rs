use crate::check::types::{EnumId, StructId};
use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::aggregates::{PackedKind, TreeAggregate, TreeSchema};
use super::eligibility::{fallthrough_only, selected_field};
use super::helpers::construction_tags;
use super::preparation::scalar_kind_at;
use super::{NativeValue, SLOT_TREE_OBJECT, ScalarKind};

#[derive(Clone, Copy)]
pub(super) struct FusedStruct {
    pub(super) project: Reg,
    pub(super) construct: Reg,
    pub(super) local: Reg,
    pub(super) start: Reg,
    pub(super) count: u32,
    pub(super) id: StructId,
    pub(super) field: u32,
    /// A scalar copy between the store and the load, emitted after the fused operation.
    pub(super) shuffle: Option<usize>,
    /// The instruction after the projection it absorbs.
    pub(super) next: usize,
}

#[derive(Clone, Copy)]
pub(super) struct FusedAggregatePair {
    pub(super) first_dst: Reg,
    pub(super) intermediate: Reg,
    pub(super) final_dst: Reg,
    pub(super) source: Reg,
    pub(super) first: PackedKind,
    pub(super) second: PackedKind,
}

#[derive(Clone, Copy)]
pub(super) struct FusedTreeWrapper {
    pub(super) inner_dst: Reg,
    pub(super) intermediate: Reg,
    pub(super) final_dst: Reg,
    pub(super) start: Reg,
    pub(super) count: u32,
    pub(super) schema: u32,
}

#[derive(Clone, Copy)]
enum DirectAbstract {
    Unknown,
    Param(u32),
    Scalar(NativeValue),
    EmptyTree(u32),
    Predicate(DirectPredicate),
}

pub(super) struct AggregateConstruction {
    dst: Reg,
    start: Reg,
    fields: u32,
    kind: PackedKind,
}

#[derive(Clone)]
struct GuardedPath {
    pc: usize,
    registers: Vec<DirectAbstract>,
    locals: Vec<DirectAbstract>,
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

#[derive(Clone, Copy)]
pub(super) struct FusionRun<'body> {
    pub(super) body: &'body Body,
    pub(super) native: &'body [bool],
    pub(super) entries: &'body [bool],
}

pub(super) fn fused_aggregate_pairs(
    run: FusionRun<'_>,
    covered: &mut [bool],
) -> (Vec<Option<FusedAggregatePair>>, Vec<bool>) {
    let body = run.body;
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some(first) = unary_construction(body.code[pc]) else {
            continue;
        };
        let Op::Assign(intermediate, local_operand!(moved, OperandMode::Move)) = body.code[pc + 1]
        else {
            continue;
        };
        let Some(second) = unary_construction(body.code[pc + 2]) else {
            continue;
        };
        let mut registers = [first.dst, intermediate, second.dst, first.start];
        registers.sort_unstable();
        if moved != first.dst
            || second.start != intermediate
            || registers.windows(2).any(|pair| pair[0] == pair[1])
            || !run_can_fuse(run, covered, pc)
        {
            continue;
        }
        fused[pc] = Some(FusedAggregatePair {
            first_dst: first.dst,
            intermediate,
            final_dst: second.dst,
            source: first.start,
            first: first.kind,
            second: second.kind,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1..=pc + 2].fill(true);
    }
    (fused, skipped)
}

pub(super) fn collect_tree_schemas(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarKind>>],
) -> (Vec<TreeSchema>, Vec<Vec<u8>>) {
    let mut schemas = Vec::new();
    let mut schema_tags = Vec::new();
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some(construction) = aggregate_construction(op, program) else {
                continue;
            };
            let tags = construction_tags(
                body,
                program,
                kinds,
                pc,
                construction.start,
                construction.fields,
            );
            if TreeAggregate::simple_schema(&schemas, &schema_tags, construction.kind, &tags)
                .is_none()
            {
                schemas
                    .push(TreeSchema::simple(construction.kind, &tags).expect("field count fits"));
                schema_tags.push(tags);
            }
        }
    }
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, ops) in body.code.windows(3).enumerate() {
            let Some(inner) = aggregate_construction(ops[0], program) else {
                continue;
            };
            let Op::Assign(intermediate, local_operand!(moved, OperandMode::Move)) = ops[1] else {
                continue;
            };
            let Some(outer) = aggregate_construction(ops[2], program) else {
                continue;
            };
            if outer.fields != 1 || moved != inner.dst || outer.start != intermediate {
                continue;
            }
            let tags = construction_tags(body, program, kinds, pc, inner.start, inner.fields);
            let simple = TreeAggregate::simple_schema(&schemas, &schema_tags, inner.kind, &tags)
                .expect("simple tree schema was collected first");
            let schema = TreeSchema::wrapper(outer.kind, simple);
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(vec![SLOT_TREE_OBJECT as u8]);
            }
        }
    }
    (schemas, schema_tags)
}

pub(super) fn fused_tree_wrappers(
    run: FusionRun<'_>,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
    covered: &mut [bool],
) -> (Vec<Option<FusedTreeWrapper>>, Vec<bool>) {
    let body = run.body;
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some(inner) = aggregate_construction(body.code[pc], program) else {
            continue;
        };
        let Op::Assign(intermediate, local_operand!(moved, OperandMode::Move)) = body.code[pc + 1]
        else {
            continue;
        };
        let Some(outer) = aggregate_construction(body.code[pc + 2], program) else {
            continue;
        };
        let outputs = [inner.dst, intermediate, outer.dst];
        if outer.fields != 1
            || moved != inner.dst
            || outer.start != intermediate
            || outputs[0] == outputs[1]
            || outputs[0] == outputs[2]
            || outputs[1] == outputs[2]
            || (inner.start..inner.start + inner.fields).any(|reg| outputs.contains(&reg))
            || !run_can_fuse(run, covered, pc)
        {
            continue;
        }
        let tags = construction_tags(body, program, kinds, pc, inner.start, inner.fields);
        let simple = TreeAggregate::simple_schema(schemas, schema_tags, inner.kind, &tags)
            .expect("inner tree schema exists");
        let expected = TreeSchema::wrapper(outer.kind, simple);
        let schema = schemas
            .iter()
            .position(|candidate| *candidate == expected)
            .and_then(|schema| u32::try_from(schema).ok())
            .expect("fused tree schema exists");
        fused[pc] = Some(FusedTreeWrapper {
            inner_dst: inner.dst,
            intermediate,
            final_dst: outer.dst,
            start: inner.start,
            count: inner.fields,
            schema,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1..=pc + 2].fill(true);
    }
    (fused, skipped)
}

pub(super) fn aggregate_construction(op: Op, program: &Program) -> Option<AggregateConstruction> {
    match op {
        Op::VariantRef(dst, id, variant) if program.enum_variant_arity(id, variant) == Some(0) => {
            Some(AggregateConstruction {
                dst,
                start: 0,
                fields: 0,
                kind: PackedKind::Enum(id, variant),
            })
        }
        _ => call_construction(op),
    }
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
        locals: vec![DirectAbstract::Unknown; body.registers as usize],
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

pub(super) fn fused_struct_projects(
    run: FusionRun<'_>,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    covered: &mut [bool],
) -> (Vec<Option<FusedStruct>>, Vec<bool>) {
    let FusionRun {
        body,
        native,
        entries,
    } = run;
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len() {
        if covered[pc] {
            continue;
        }
        let Op::Call(construct, Callee::Struct(id), start, count, 0) = body.code[pc] else {
            continue;
        };
        let Some(store_pc) = pc.checked_add(1) else {
            continue;
        };
        let Some(Op::Store(local_place!(local), local_operand!(stored, OperandMode::Move))) =
            body.code.get(store_pc).copied()
        else {
            continue;
        };
        if stored != construct {
            continue;
        }

        for middle in 0..=1 {
            let project_pc = pc + 2 + middle;
            let Some(Op::Load(project, local_operand!(source, path, OperandMode::Move))) =
                body.code.get(project_pc).copied()
            else {
                continue;
            };
            let Some(field) = selected_field(program, path) else {
                continue;
            };
            let release_pc = project_pc + 1;
            if source != local
                || field >= count
                || body.code.get(release_pc) != Some(&Op::Release(local))
                || [construct, local].contains(&project)
                || (pc..=release_pc).any(|pc| !native[pc] || covered[pc])
                || (store_pc..=release_pc).any(|pc| entries[pc] || !fallthrough_only(body, pc))
                || (middle == 1 && !scalar_shuffle(body, program, kinds, pc + 2, [local, project]))
            {
                continue;
            }
            fused[pc] = Some(FusedStruct {
                project,
                construct,
                local,
                start,
                count,
                id,
                field,
                shuffle: (middle == 1).then_some(pc + 2),
                next: release_pc + 1,
            });
            covered[pc..=release_pc].fill(true);
            skipped[store_pc..=release_pc].fill(true);
            break;
        }
    }
    (fused, skipped)
}

fn unary_construction(op: Op) -> Option<AggregateConstruction> {
    call_construction(op).filter(|construction| construction.fields == 1)
}

fn run_can_fuse(run: FusionRun<'_>, covered: &[bool], pc: usize) -> bool {
    let FusionRun {
        body,
        native,
        entries,
    } = run;
    !((pc..=pc + 2).any(|pc| !native[pc] || covered[pc])
        || entries[pc + 1]
        || entries[pc + 2]
        || !fallthrough_only(body, pc + 1)
        || !fallthrough_only(body, pc + 2))
}

fn call_construction(op: Op) -> Option<AggregateConstruction> {
    let Op::Call(dst, callee, start, fields, 0) = op else {
        return None;
    };
    let kind = match callee {
        Callee::Struct(id) => PackedKind::Struct(id),
        Callee::Variant(id, variant) => PackedKind::Enum(id, variant),
        _ => return None,
    };
    Some(AggregateConstruction {
        dst,
        start,
        fields,
        kind,
    })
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
    conditions.retain(|condition| {
        condition.expected
            || !matches!(
                &condition.predicate,
                DirectPredicate::Variant { param, id, variant }
                    if positive_variants.iter().any(
                        |(positive_param, positive_id, positive_variant)| {
                            param == positive_param
                                && id == positive_id
                                && variant != positive_variant
                        }
                    )
            )
    });
    let summary = DirectGuardedReturn {
        conditions,
        path_conditions,
        result,
    };
    let safe_negative_variants = summary.conditions.iter().all(|condition| {
        condition.expected
            || !matches!(condition.predicate, DirectPredicate::Variant { .. })
            || summary.conditions.iter().any(|positive| {
                positive.expected
                    && matches!(
                        (&condition.predicate, &positive.predicate),
                        (
                            DirectPredicate::Variant { param, .. },
                            DirectPredicate::Variant {
                                param: positive,
                                ..
                            }
                        ) if param == positive
                    )
            })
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
        Op::Assign(dst, local_operand!(src, OperandMode::Copy)) => {
            state.registers[dst as usize] = state.registers[src as usize];
        }
        Op::Load(dst, local_operand!(src, OperandMode::Copy)) => {
            state.registers[dst as usize] = state.locals[src as usize];
        }
        Op::Assign(dst, local_operand!(src, OperandMode::Move)) => {
            state.registers[dst as usize] = state.registers[src as usize];
            state.registers[src as usize] = DirectAbstract::Unknown;
        }
        Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy)) => {
            state.locals[dst as usize] = state.registers[src as usize];
        }
        Op::Store(local_place!(dst), local_operand!(src, OperandMode::Move)) => {
            state.locals[dst as usize] = state.registers[src as usize];
            state.registers[src as usize] = DirectAbstract::Unknown;
        }
        Op::Load(dst, local_operand!(src, OperandMode::Move)) => {
            state.registers[dst as usize] = state.locals[src as usize];
            state.locals[src as usize] = DirectAbstract::Unknown;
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

fn scalar_shuffle(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    pc: usize,
    forbidden: [Reg; 2],
) -> bool {
    let (Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
    | Op::Load(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
    | Op::Store(local_place!(dst), local_operand!(src, OperandMode::Copy | OperandMode::Move))) =
        body.code[pc]
    else {
        return false;
    };
    !forbidden.contains(&dst)
        && !forbidden.contains(&src)
        && !body.cells.contains(&dst)
        && !body.cells.contains(&src)
        && scalar_kind_at(body, program, kinds, pc, src).is_some()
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
