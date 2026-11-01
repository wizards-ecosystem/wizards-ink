use crate::check::types::StructId;
use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::ScalarType;
use super::aggregates::{PackedKind, TreeAggregate, TreeSchema, construction_tags};
use super::eligibility::{fallthrough_only, selected_field};
use super::preparation::scalar_kind_at;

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

pub(super) struct AggregateConstruction {
    pub(super) dst: Reg,
    pub(super) start: Reg,
    pub(super) fields: u32,
    pub(super) kind: PackedKind,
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
        if moved != first.dst
            || second.start != intermediate
            || !all_distinct(&[first.dst, intermediate, second.dst, first.start])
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

pub(super) fn fused_tree_wrappers(
    run: FusionRun<'_>,
    program: &Program,
    kinds: &[Option<ScalarType>],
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
            || !all_distinct(&outputs)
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

pub(super) fn fused_struct_projects(
    run: FusionRun<'_>,
    program: &Program,
    kinds: &[Option<ScalarType>],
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
        let store_pc = pc + 1;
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

fn all_distinct(registers: &[Reg]) -> bool {
    registers
        .iter()
        .enumerate()
        .all(|(at, reg)| !registers[..at].contains(reg))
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

fn scalar_shuffle(
    body: &Body,
    program: &Program,
    kinds: &[Option<ScalarType>],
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
