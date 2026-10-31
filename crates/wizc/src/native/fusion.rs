use crate::check::types::{EnumId, StructId};
use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Operand, Place, Reg, Root};

use super::aggregates::{PackedKind, TreeAggregate, TreeSchema};
use super::eligibility::{DirectAbstract, fallthrough_only, selected_field};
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

pub(super) fn fused_aggregate_pairs(
    body: &Body,
    native: &[bool],
    entries: &[bool],
    covered: &mut [bool],
) -> (Vec<Option<FusedAggregatePair>>, Vec<bool>) {
    fn unary(op: Op) -> Option<(Reg, Reg, PackedKind)> {
        match op {
            Op::Call(dst, Callee::Struct(id), start, 1, 0) => {
                Some((dst, start, PackedKind::Struct(id)))
            }
            Op::Call(dst, Callee::Variant(id, variant), start, 1, 0) => {
                Some((dst, start, PackedKind::Enum(id, variant)))
            }
            _ => None,
        }
    }

    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((first_dst, source, first)) = unary(body.code[pc]) else {
            continue;
        };
        let Op::Assign(
            intermediate,
            Operand {
                place:
                    Place {
                        root: Root::Local(moved),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) = body.code[pc + 1]
        else {
            continue;
        };
        let Some((final_dst, second_source, second)) = unary(body.code[pc + 2]) else {
            continue;
        };
        let mut registers = [first_dst, intermediate, final_dst, source];
        registers.sort_unstable();
        if moved != first_dst
            || second_source != intermediate
            || registers.windows(2).any(|pair| pair[0] == pair[1])
            || (pc..=pc + 2).any(|at| !native[at] || covered[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        fused[pc] = Some(FusedAggregatePair {
            first_dst,
            intermediate,
            final_dst,
            source,
            first,
            second,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

pub(super) fn aggregate_construction(
    op: Op,
    program: &Program,
) -> Option<(Reg, Reg, u32, PackedKind)> {
    match op {
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            Some((dst, start, count, PackedKind::Struct(id)))
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            Some((dst, start, count, PackedKind::Enum(id, variant)))
        }
        Op::VariantRef(dst, id, variant) if program.enum_variant_arity(id, variant) == Some(0) => {
            Some((dst, 0, 0, PackedKind::Enum(id, variant)))
        }
        _ => None,
    }
}

pub(super) fn collect_tree_schemas(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarKind>>],
) -> (Vec<TreeSchema>, Vec<Vec<u8>>) {
    let mut schemas = Vec::new();
    let mut schema_tags = Vec::new();
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, op) in body.code.iter().copied().enumerate() {
            let Some((_, start, fields, kind)) = aggregate_construction(op, program) else {
                continue;
            };
            let tags = construction_tags(body, program, kinds, pc, start, fields);
            if TreeAggregate::simple_schema(&schemas, &schema_tags, kind, &tags).is_none() {
                schemas.push(TreeSchema::simple(kind, &tags).expect("field count fits"));
                schema_tags.push(tags);
            }
        }
    }
    for (body, kinds) in program.bodies.iter().zip(body_kinds) {
        for (pc, ops) in body.code.windows(3).enumerate() {
            let Some((inner_dst, inner_start, inner_fields, inner_kind)) =
                aggregate_construction(ops[0], program)
            else {
                continue;
            };
            let Op::Assign(
                intermediate,
                Operand {
                    place:
                        Place {
                            root: Root::Local(moved),
                            path: 0,
                        },
                    mode: OperandMode::Move,
                },
            ) = ops[1]
            else {
                continue;
            };
            let Some((_, outer_start, 1, outer_kind)) = aggregate_construction(ops[2], program)
            else {
                continue;
            };
            if moved != inner_dst || outer_start != intermediate {
                continue;
            }
            let tags = construction_tags(body, program, kinds, pc, inner_start, inner_fields);
            let inner = TreeAggregate::simple_schema(&schemas, &schema_tags, inner_kind, &tags)
                .expect("simple tree schema was collected first");
            let schema = TreeSchema::wrapper(outer_kind, inner);
            if !schemas.contains(&schema) {
                schemas.push(schema);
                schema_tags.push(vec![SLOT_TREE_OBJECT as u8]);
            }
        }
    }
    (schemas, schema_tags)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the fuser takes the body's kind proofs, its eligibility and the schema table"
)]
pub(super) fn fused_tree_wrappers(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    native: &[bool],
    entries: &[bool],
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
    covered: &mut [bool],
) -> (Vec<Option<FusedTreeWrapper>>, Vec<bool>) {
    let mut fused = vec![None; body.code.len()];
    let mut skipped = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(2) {
        let Some((inner_dst, start, count, inner_kind)) =
            aggregate_construction(body.code[pc], program)
        else {
            continue;
        };
        let Op::Assign(
            intermediate,
            Operand {
                place:
                    Place {
                        root: Root::Local(moved),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) = body.code[pc + 1]
        else {
            continue;
        };
        let Some((final_dst, outer_start, 1, outer_kind)) =
            aggregate_construction(body.code[pc + 2], program)
        else {
            continue;
        };
        let outputs = [inner_dst, intermediate, final_dst];
        if moved != inner_dst
            || outer_start != intermediate
            || outputs[0] == outputs[1]
            || outputs[0] == outputs[2]
            || outputs[1] == outputs[2]
            || (start..start + count).any(|reg| outputs.contains(&reg))
            || (pc..=pc + 2).any(|at| !native[at] || covered[at])
            || entries[pc + 1]
            || entries[pc + 2]
            || !fallthrough_only(body, pc + 1)
            || !fallthrough_only(body, pc + 2)
        {
            continue;
        }
        let tags = construction_tags(body, program, kinds, pc, start, count);
        let inner = TreeAggregate::simple_schema(schemas, schema_tags, inner_kind, &tags)
            .expect("inner tree schema exists");
        let expected = TreeSchema::wrapper(outer_kind, inner);
        let schema = schemas
            .iter()
            .position(|candidate| *candidate == expected)
            .and_then(|schema| u32::try_from(schema).ok())
            .expect("fused tree schema exists");
        fused[pc] = Some(FusedTreeWrapper {
            inner_dst,
            intermediate,
            final_dst,
            start,
            count,
            schema,
        });
        covered[pc..=pc + 2].fill(true);
        skipped[pc + 1] = true;
        skipped[pc + 2] = true;
    }
    (fused, skipped)
}

pub(super) fn direct_guarded_returns(
    body: &Body,
    program: &Program,
    schemas: &[TreeSchema],
    schema_tags: &[Vec<u8>],
) -> Vec<DirectGuardedReturn> {
    #[derive(Clone)]
    struct State {
        pc: usize,
        registers: Vec<DirectAbstract>,
        locals: Vec<DirectAbstract>,
        conditions: Vec<DirectCondition>,
    }

    fn scalar_eq(a: DirectAbstract, b: DirectAbstract) -> Option<DirectPredicate> {
        match (a, b) {
            (DirectAbstract::Param(param), DirectAbstract::Scalar(value))
            | (DirectAbstract::Scalar(value), DirectAbstract::Param(param)) => {
                Some(DirectPredicate::ScalarEq { param, value })
            }
            _ => None,
        }
    }

    let mut registers = vec![DirectAbstract::Unknown; body.registers as usize];
    for param in 0..body.param_count() {
        registers[param as usize] = DirectAbstract::Param(param);
    }
    let mut pending = vec![State {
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
                Op::Int(dst, value) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Int(value));
                }
                Op::Bool(dst, value) => {
                    state.registers[dst as usize] =
                        DirectAbstract::Scalar(NativeValue::Bool(value));
                }
                Op::Unit(dst) => {
                    state.registers[dst as usize] = DirectAbstract::Scalar(NativeValue::Unit);
                }
                Op::VariantRef(dst, id, variant)
                    if program.enum_variant_arity(id, variant) == Some(0) =>
                {
                    let schema = TreeAggregate::simple_schema(
                        schemas,
                        schema_tags,
                        PackedKind::Enum(id, variant),
                        &[],
                    )
                    .expect("zero-field enum has a tree schema");
                    state.registers[dst as usize] = DirectAbstract::EmptyTree(schema);
                }
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) => {
                    state.registers[dst as usize] = state.registers[src as usize];
                }
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) => {
                    state.registers[dst as usize] = state.locals[src as usize];
                }
                Op::Assign(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => {
                    state.registers[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::Store(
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
                        mode: OperandMode::Copy,
                    },
                ) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                }
                Op::Store(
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
                        mode: OperandMode::Move,
                    },
                ) => {
                    state.locals[dst as usize] = state.registers[src as usize];
                    state.registers[src as usize] = DirectAbstract::Unknown;
                }
                Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(src),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => {
                    state.registers[dst as usize] = state.locals[src as usize];
                    state.locals[src as usize] = DirectAbstract::Unknown;
                }
                Op::Eq(dst, a, b) => {
                    state.registers[dst as usize] =
                        scalar_eq(state.registers[a as usize], state.registers[b as usize])
                            .map_or(DirectAbstract::Unknown, DirectAbstract::Predicate);
                }
                Op::IsVariant(dst, src, id, variant) => {
                    state.registers[dst as usize] = match state.registers[src as usize] {
                        DirectAbstract::Param(param) => {
                            DirectAbstract::Predicate(DirectPredicate::Variant {
                                param,
                                id,
                                variant,
                            })
                        }
                        _ => DirectAbstract::Unknown,
                    };
                }
                Op::Release(reg) => {
                    state.registers[reg as usize] = DirectAbstract::Unknown;
                }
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
                    let result = match state.registers[reg as usize] {
                        DirectAbstract::Scalar(value) => DirectConstant::Scalar(value),
                        DirectAbstract::EmptyTree(schema) => DirectConstant::EmptyTree(schema),
                        _ => break,
                    };
                    let path_conditions = state.conditions.clone();
                    let positive_variants = state
                        .conditions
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
                    state.conditions.retain(|condition| {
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
                        conditions: state.conditions,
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
                    if safe_negative_variants && !summaries.contains(&summary) {
                        summaries.push(summary);
                    }
                    break;
                }
                _ => break,
            }
            state.pc = next;
        }
    }
    summaries
}

pub(super) fn fused_struct_projects(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarKind>],
    native: &[bool],
    entries: &[bool],
    covered: &mut [bool],
) -> (Vec<Option<FusedStruct>>, Vec<bool>) {
    fn scalar_shuffle(
        body: &Body,
        program: &Program,
        kinds: &[Option<ScalarKind>],
        pc: usize,
        forbidden: [Reg; 2],
    ) -> bool {
        let (dst, src) = match body.code[pc] {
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
                    mode: OperandMode::Copy | OperandMode::Move,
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
            ) => (dst, src),
            _ => return false,
        };
        !forbidden.contains(&dst)
            && !forbidden.contains(&src)
            && !body.cells.contains(&dst)
            && !body.cells.contains(&src)
            && scalar_kind_at(body, program, kinds, pc, src).is_some()
    }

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
        let Some(Op::Store(
            Place {
                root: Root::Local(local),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(stored),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )) = body.code.get(store_pc).copied()
        else {
            continue;
        };
        if stored != construct {
            continue;
        }

        for middle in 0..=1 {
            let project_pc = pc + 2 + middle;
            let Some(Op::Load(
                project,
                Operand {
                    place:
                        Place {
                            root: Root::Local(source),
                            path,
                        },
                    mode: OperandMode::Move,
                },
            )) = body.code.get(project_pc).copied()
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
                || (pc..=release_pc).any(|at| !native[at] || covered[at])
                || (store_pc..=release_pc).any(|at| entries[at] || !fallthrough_only(body, at))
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
