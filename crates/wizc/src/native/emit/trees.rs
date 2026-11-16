use cranelift::codegen::ir::MemFlagsData;
use cranelift::frontend::Variable;
use cranelift::prelude::{FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::check::types::EnumId;
use crate::native::aggregates::construction_tags;
use crate::native::aggregates::{PackedKind, TreeAggregate, TreeSchema};
use crate::native::dataflow::unique_reaching_assignment;
use crate::native::eligibility::DirectParameterKind;
use crate::native::escape::{RegionPlan, StackUse};
use crate::native::fusion::aggregate_construction;
use crate::native::guarded_returns::{DirectConstant, DirectGuardedReturn, DirectPredicate};
use crate::native::preparation::scalar_kind_at;
use crate::native::regions::guaranteed_tree_value;
use crate::native::registers::NativeRegisters;
use crate::native::state::{
    IMMUTABLE_MEMORY, REGION_MARK_SLOTS, STATE_FRAME_DEPTH, STATE_REGION_MARKS, STATE_TREE_VIEW,
    TREE_ENABLED, TREE_FIELD_CAPACITY, TREE_FIELD_LEN, TREE_FIELDS, TREE_SCHEMA_ID,
    TREE_SCHEMA_NESTED, TREE_SCHEMA_SCALAR_FIELDS, TREE_SCHEMA_TAG, TREE_SCHEMA_VARIANT,
    TREE_SCHEMAS,
};
use crate::native::{SLOT_TREE_BORROWED, SLOT_TREE_OBJECT, ScalarType};
use crate::vm::code::{BodyId, Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};

use super::collections::resize_integer;
use super::{
    EmitContext, emit_helper_call, emit_register_helper_call, emit_state_helper_call, store_reg,
};

/// E-7's arena marks: the tree arena's length where a region opened, or `u64::MAX` where it is unknown.
pub(in crate::native) struct RegionMarks {
    pub(in crate::native) body: Option<Variable>,
    pub(in crate::native) loops: Vec<Option<LoopMark>>,
}

/// A resumable entry keeps the root frame's loop marks in the state, so a suspension does not lose them.
#[derive(Clone, Copy)]
pub(in crate::native) struct LoopMark {
    pub(in crate::native) mark: Variable,
    slot: Option<i32>,
}

impl RegionMarks {
    pub(in crate::native) fn declare(
        builder: &mut FunctionBuilder<'_>,
        plan: Option<RegionPlan>,
        len: usize,
        direct_entry: bool,
    ) -> Self {
        let Some(plan) = plan else {
            return Self {
                body: None,
                loops: vec![None; len],
            };
        };
        let mut slots = (0..REGION_MARK_SLOTS).filter(|_| !direct_entry);
        Self {
            body: plan.at_return.then(|| builder.declare_var(types::I64)),
            loops: plan
                .loops
                .into_iter()
                .map(|header| {
                    header.then(|| LoopMark {
                        mark: builder.declare_var(types::I64),
                        slot: slots
                            .next()
                            .map(|slot| STATE_REGION_MARKS + (slot * size_of::<u64>()) as i32),
                    })
                })
                .collect(),
        }
    }

    /// In the entry block: a direct entry opens its activation; a resumable one learns at its resume point.
    pub(in crate::native) fn enter(
        &self,
        builder: &mut FunctionBuilder<'_>,
        state: Value,
        direct_entry: bool,
    ) {
        let unknown = builder.ins().iconst(types::I64, -1);
        for mark in self.loops.iter().flatten() {
            builder.def_var(mark.mark, unknown);
        }
        if let Some(mark) = self.body {
            let opened = if direct_entry {
                tree_field_len(builder, state)
            } else {
                unknown
            };
            builder.def_var(mark, opened);
        }
    }

    /// Any point of an activation or iteration bounds what it allocated after that point; the root
    /// frame recovers the marks it kept before it was suspended.
    pub(in crate::native) fn resume(&self, builder: &mut FunctionBuilder<'_>, state: Value) {
        let opened = tree_field_len(builder, state);
        if let Some(mark) = self.body {
            builder.def_var(mark, opened);
        }
        for mark in self.loops.iter().flatten() {
            let resumed = match mark.slot {
                Some(slot) => {
                    let root = root_frame(builder, state);
                    let kept = builder
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), state, slot);
                    builder.ins().select(root, kept, opened)
                }
                None => opened,
            };
            builder.def_var(mark.mark, resumed);
        }
    }

    pub(in crate::native) fn open_loop(
        &self,
        builder: &mut FunctionBuilder<'_>,
        state: Value,
        header: usize,
    ) {
        if let Some(mark) = self.loops[header] {
            reopen_region(builder, state, mark);
        }
    }
}

pub(super) fn reopen_region(builder: &mut FunctionBuilder<'_>, state: Value, mark: LoopMark) {
    let opened = tree_field_len(builder, state);
    builder.def_var(mark.mark, opened);
    if let Some(slot) = mark.slot {
        let root = root_frame(builder, state);
        let kept = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), state, slot);
        let kept = builder.ins().select(root, opened, kept);
        builder
            .ins()
            .store(MemFlagsData::trusted(), kept, state, slot);
    }
}

fn root_frame(builder: &mut FunctionBuilder<'_>, state: Value) -> Value {
    let depth = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        state,
        STATE_FRAME_DEPTH,
    );
    builder.ins().icmp_imm_s(IntCC::Equal, depth, 0)
}

/// Truncates the arena to `mark`; a counted run takes the helper so each discarded tree is one free.
pub(super) fn emit_region_reset(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    mark: Variable,
) {
    let view = builder
        .ins()
        .iadd_imm_s(context.state, i64::from(STATE_TREE_VIEW));
    let enabled = builder
        .ins()
        .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
    let mark = builder.use_var(mark);
    let inline = builder.create_block();
    let counted = builder.create_block();
    let joined = builder.create_block();
    builder.set_cold_block(counted);
    builder.ins().brif(enabled, inline, &[], counted, &[]);

    builder.switch_to_block(inline);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, TREE_FIELD_LEN);
    let truncated = builder.ins().umin(len, mark);
    builder
        .ins()
        .store(MemFlagsData::trusted(), truncated, view, TREE_FIELD_LEN);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(counted);
    builder
        .ins()
        .call(context.helpers.region_reset, &[context.state, mark]);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

/// Candidate B: a projection-only construction lives in its stack slot and its register stays empty.
pub(super) fn emit_stack_use(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    op: Op,
    lowered: StackUse,
) {
    let regs = context.regs;
    match (lowered, op) {
        (StackUse::Construct { fields }, _) => {
            let construction = aggregate_construction(op, context.program)
                .expect("a stack slot holds a construction");
            for (offset, reg) in (construction.start..construction.start + fields).enumerate() {
                let slot = context.stack_slots[pc].expect("a stack construction has its slot");
                let value = regs.value(builder, reg);
                let pointer = builder.func.dfg.value_type(context.state);
                builder
                    .ins()
                    .stack_store(pointer, value, slot, (offset * size_of::<i64>()) as i32);
                regs.clear(builder, reg);
            }
            regs.clear(builder, construction.dst);
            emit_stack_count(builder, context, 1);
        }
        (StackUse::Project { site, field, tag }, Op::Load(target, _)) => {
            let slot = context.stack_slots[site].expect("a stack projection names its slot");
            let pointer = builder.func.dfg.value_type(context.state);
            let value = builder.ins().stack_load(
                pointer,
                types::I64,
                slot,
                (field as usize * size_of::<i64>()) as i32,
            );
            let tag = builder.ins().iconst(types::I64, tag);
            regs.set(builder, target, value, tag);
        }
        (StackUse::Variant { matches }, Op::IsVariant(target, ..)) => {
            let matches = builder.ins().iconst(types::I64, i64::from(matches));
            store_reg(builder, regs, target, matches, ScalarType::Bool);
        }
        (StackUse::Release, Op::Release(reg)) => {
            regs.clear(builder, reg);
            emit_stack_count(builder, context, -1);
        }
        _ => unreachable!("a stack lowering matches its instruction"),
    }
}

/// Counting runs see a stack value as one allocation and one free (E-7, decision 2).
fn emit_stack_count(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, delta: i64) {
    let view = builder
        .ins()
        .iadd_imm_s(context.state, i64::from(STATE_TREE_VIEW));
    let enabled = builder
        .ins()
        .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
    let counted = builder.create_block();
    let joined = builder.create_block();
    builder.set_cold_block(counted);
    builder.ins().brif(enabled, joined, &[], counted, &[]);
    builder.switch_to_block(counted);
    let delta = builder.ins().iconst(types::I64, delta);
    builder
        .ins()
        .call(context.helpers.count_stack_value, &[delta]);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

fn tree_field_len(builder: &mut FunctionBuilder<'_>, state: Value) -> Value {
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, TREE_FIELD_LEN)
}

pub(in crate::native) fn direct_static_tree_body(
    body: BodyId,
    parameters: &[Vec<DirectParameterKind>],
    guarded_returns: &[Vec<DirectGuardedReturn>],
) -> bool {
    parameters[body.0 as usize].contains(&DirectParameterKind::Tree)
        || guarded_returns[body.0 as usize]
            .iter()
            .any(|summary| matches!(summary.result, DirectConstant::EmptyTree(_)))
}

pub(super) fn emit_tree_field_is_scalar(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    handle: Value,
    field: u32,
    scalar_schemas: &[usize],
) -> Value {
    if scalar_schemas.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut scalar = builder.ins().iconst(types::I8, 0);
        for &candidate in scalar_schemas {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            scalar = builder.ins().bor(scalar, same);
        }
        return scalar;
    }
    let schema = tree_schema_pointer(builder, context.state, handle);
    let fields = builder.ins().load(
        types::I64,
        IMMUTABLE_MEMORY,
        schema,
        TREE_SCHEMA_SCALAR_FIELDS,
    );
    let bit = builder.ins().band_imm_u(fields, 1_i64 << field.min(63));
    builder.ins().icmp_imm_s(IntCC::NotEqual, bit, 0)
}

pub(super) fn emit_tree_project(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    field: u32,
) {
    let handle = context.regs.value(builder, src);
    let result_kind = context.body.scalar_results[pc];
    let projected_tag = result_kind.map_or(SLOT_TREE_OBJECT, ScalarType::tag);
    if field != 0 || result_kind.is_some() {
        let field_pointer =
            tree_field_pointer(builder, context.state, context.tree_fields, handle, field);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), field_pointer, 0);
        let tag = builder.ins().iconst(types::I64, projected_tag);
        context.regs.set(builder, dst, value, tag);
        return;
    }
    let nested_candidates = context
        .tree_schemas
        .iter()
        .enumerate()
        .filter_map(|(schema, candidate)| {
            (candidate.nested != u32::MAX).then_some((schema, candidate.nested))
        })
        .collect::<Vec<_>>();
    let nested = if nested_candidates.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut nested = builder.ins().iconst(types::I32, i64::from(u32::MAX));
        for (candidate, target) in nested_candidates {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            let target = builder.ins().iconst(types::I32, i64::from(target));
            nested = builder.ins().select(same, target, nested);
        }
        nested
    } else {
        let schema = tree_schema_pointer(builder, context.state, handle);
        builder
            .ins()
            .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_NESTED)
    };
    let has_nested = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, nested, i64::from(u32::MAX));
    let project_nested = builder.create_block();
    let project_field = builder.create_block();
    let joined = builder.create_block();
    builder
        .ins()
        .brif(has_nested, project_nested, &[], project_field, &[]);

    builder.switch_to_block(project_nested);
    let root = builder.ins().band_imm_u(handle, i64::from(u32::MAX));
    let nested = builder.ins().uextend(types::I64, nested);
    let nested = builder.ins().ishl_imm_u(nested, 32);
    let value = builder.ins().bor(root, nested);
    let tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    context.regs.set(builder, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(project_field);
    let field_pointer =
        tree_field_pointer(builder, context.state, context.tree_fields, handle, field);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), field_pointer, 0);
    let tag = builder.ins().iconst(types::I64, projected_tag);
    context.regs.set(builder, dst, value, tag);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

pub(super) fn emit_field_path_helper(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    path: u32,
    mode: OperandMode,
) {
    let (data, count) = context.field_paths[&path];
    let pointer = builder.func.dfg.value_type(context.state);
    let fields = builder.ins().symbol_value(pointer, data);
    let args = [
        context.state,
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(src)),
        fields,
        builder.ins().iconst(types::I32, i64::from(count)),
        builder
            .ins()
            .iconst(types::I32, i64::from(mode == OperandMode::Move)),
    ];
    emit_helper_call(
        builder,
        context.regs,
        &[dst, src],
        context.helpers.field,
        &args,
        context.exit,
        pc,
    );
}

pub(super) fn emit_tree_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    kind: PackedKind,
) {
    let tags = construction_tags(
        context.body,
        context.program,
        context.kinds,
        pc,
        start,
        count,
    );
    let schema =
        TreeAggregate::simple_schema(context.tree_schemas, context.tree_schema_tags, kind, &tags)
            .expect("native aggregate construction has a tree schema");
    emit_tree_construct_schema(builder, context, pc, dst, start, count, schema);
}

pub(super) fn emit_tree_construct_schema(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    schema: u32,
) {
    let EmitContext {
        state,
        regs,
        body,
        tree_schemas,
        tree_schema_tags,
        program,
        entries,
        ..
    } = context;
    let storage_schema =
        TreeAggregate::storage_schema(tree_schemas, schema).expect("tree storage schema exists");
    let expected_tags = &tree_schema_tags[storage_schema as usize];
    debug_assert_eq!(expected_tags.len(), count as usize);
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    let field_len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, TREE_FIELD_LEN);
    let field_capacity = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        view,
        TREE_FIELD_CAPACITY,
    );
    let enabled = builder
        .ins()
        .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
    let enabled = builder.ins().icmp_imm_s(IntCC::NotEqual, enabled, 0);
    let next_field_len = builder.ins().iadd_imm_s(field_len, i64::from(count));
    let field_room = builder.ins().icmp(
        IntCC::UnsignedLessThanOrEqual,
        next_field_len,
        field_capacity,
    );
    let handle_room = builder.ins().icmp_imm_s(
        IntCC::UnsignedLessThanOrEqual,
        next_field_len,
        i64::from(u32::MAX),
    );
    let field_room = builder.ins().band(field_room, handle_room);
    let mut valid = builder.ins().iconst(types::I8, 1);
    for (reg, expected) in (start..start + count).zip(expected_tags.iter().copied()) {
        if expected != SLOT_TREE_OBJECT as u8
            || guaranteed_tree_value(body, program, entries, pc, reg)
        {
            continue;
        }
        let tag = regs.tag(builder, reg);
        let field_valid = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, i64::from(expected));
        valid = builder.ins().band(valid, field_valid);
    }
    let fast_enough = builder.ins().band(field_room, valid);
    let fast_enough = builder.ins().band(fast_enough, enabled);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(fast_enough, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    emit_tree_field_stores(builder, regs, view, field_len, next_field_len, start, count);
    let root = if count == 0 {
        builder.ins().iconst(types::I64, i64::from(u32::MAX))
    } else {
        field_len
    };
    let schema_bits = builder
        .ins()
        .iconst(types::I64, ((u64::from(schema)) << 32) as i64);
    let handle = builder.ins().bor(root, schema_bits);
    let tree_tag = builder.ins().iconst(types::I64, SLOT_TREE_OBJECT);
    regs.set(builder, dst, handle, tree_tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_tree_construct_helper(builder, context, pc, dst, (start, count), schema);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

pub(in crate::native) fn emit_direct_predicate(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    start: Reg,
    predicate: DirectPredicate,
) -> Value {
    let EmitContext { regs, .. } = context;
    match predicate {
        DirectPredicate::ScalarEq { param, value } => {
            let source = start + param;
            let source_value = regs.value(builder, source);
            let same_value = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_value, value.bits());
            if direct_scalar_kind_at(context, pc, source) == Some(value.kind()) {
                return same_value;
            }
            let source_tag = regs.tag(builder, source);
            let same_tag = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, value.kind().tag());
            builder.ins().band(same_value, same_tag)
        }
        DirectPredicate::Variant { param, id, variant } => {
            let source = start + param;
            let tag = regs.tag(builder, source);
            let owned = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
            let borrowed = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(owned, borrowed);
            let read_schema = builder.create_block();
            let joined = builder.create_block();
            let result = builder.append_block_param(joined, types::I8);
            let not_tree = builder.ins().iconst(types::I8, 0);
            builder
                .ins()
                .brif(tree, read_schema, &[], joined, &[not_tree.into()]);

            builder.switch_to_block(read_schema);
            let handle = regs.value(builder, source);
            let matches = emit_tree_variant_match(builder, context, handle, id, variant);
            builder.ins().jump(joined, &[matches.into()]);

            builder.switch_to_block(joined);
            result
        }
    }
}

pub(in crate::native) fn direct_scalar_kind_at(
    context: EmitContext<'_>,
    mut before: usize,
    mut reg: Reg,
) -> Option<ScalarType> {
    for _ in 0..context.body.code.len().max(1) {
        // A cell register holds the cell; the scalar kind is its content's.
        if context.body.cells.contains(&reg) {
            return None;
        }
        if let Some(kind) = context.kinds[reg as usize]
            .or_else(|| scalar_kind_at(context.body, context.program, context.kinds, before, reg))
        {
            return Some(kind);
        }
        let (pc, op) = unique_reaching_assignment(context.body, context.program, before, reg)?;
        if let Some(kind) = context.body.scalar_results.get(pc).copied().flatten() {
            return Some(kind);
        }
        match op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                let body = context.program.callee_body(callee)?;
                return context.program.body(body).result_scalar;
            }
            Op::Assign(_, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
                before = pc;
                reg = src;
            }
            Op::Load(_, local_operand!(local, OperandMode::Copy | OperandMode::Move)) => {
                let (store, op) =
                    unique_reaching_assignment(context.body, context.program, pc, local)?;
                let Op::Store(
                    local_place!(_),
                    local_operand!(source, OperandMode::Copy | OperandMode::Move),
                ) = op
                else {
                    return None;
                };
                before = store;
                reg = source;
            }
            _ => return None,
        }
    }
    None
}

pub(super) fn emit_is_variant(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    id: EnumId,
    variant: u32,
) {
    let regs = context.regs;
    let source_tag = regs.tag(builder, src);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_BORROWED);
    let tree = builder.ins().bor(owned, borrowed);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(tree, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    emit_tree_is_variant(builder, context, dst, src, id, variant);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[dst, src],
        context.helpers.is_variant,
        &[
            i64::from(dst),
            i64::from(src),
            i64::from(id.0),
            i64::from(variant),
        ],
    );
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

fn tree_schema_pointer(builder: &mut FunctionBuilder<'_>, state: Value, handle: Value) -> Value {
    let pointer = builder.func.dfg.value_type(state);
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    let schemas = builder
        .ins()
        .load(pointer, IMMUTABLE_MEMORY, view, TREE_SCHEMAS);
    let schema = builder.ins().ushr_imm_u(handle, 32);
    let schema = resize_integer(builder, schema, pointer);
    let offset = builder
        .ins()
        .imul_imm_s(schema, size_of::<TreeSchema>() as i64);
    builder.ins().iadd(schemas, offset)
}

fn tree_field_pointer(
    builder: &mut FunctionBuilder<'_>,
    state: Value,
    cached_fields: Option<Value>,
    handle: Value,
    field: u32,
) -> Value {
    let pointer = builder.func.dfg.value_type(state);
    let fields = cached_fields.unwrap_or_else(|| {
        let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
        builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS)
    });
    let start = builder.ins().ireduce(types::I32, handle);
    let index = builder.ins().iadd_imm_s(start, i64::from(field));
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    builder.ins().iadd(fields, offset)
}

fn emit_tree_field_stores(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    view: Value,
    field_len: Value,
    next_field_len: Value,
    start: Reg,
    count: u32,
) {
    let pointer = builder.func.dfg.value_type(view);
    let fields = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS);
    for (offset, reg) in (start..start + count).enumerate() {
        let index = builder.ins().iadd_imm_s(field_len, offset as i64);
        let index = resize_integer(builder, index, pointer);
        let byte_offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let field = builder.ins().iadd(fields, byte_offset);
        let value = regs.value(builder, reg);
        builder
            .ins()
            .store(MemFlagsData::trusted(), value, field, 0);
    }
    builder.ins().store(
        MemFlagsData::trusted(),
        next_field_len,
        view,
        TREE_FIELD_LEN,
    );
    for reg in start..start + count {
        regs.clear(builder, reg);
    }
}

fn emit_tree_construct_helper(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    schema: u32,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        body,
        ..
    } = context;
    let args = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, i64::from(body.registers)),
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(start)),
        builder.ins().iconst(types::I32, i64::from(count)),
        builder.ins().iconst(types::I32, i64::from(schema)),
    ];
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_register_helper_call(
        builder,
        regs,
        &affected,
        helpers.tree_construct,
        &args,
        exit,
        pc,
    );
}

fn emit_tree_variant_match(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    handle: Value,
    id: EnumId,
    variant: u32,
) -> Value {
    let candidates = context
        .tree_schemas
        .iter()
        .enumerate()
        .filter_map(|(schema, candidate)| {
            (candidate.kind() == PackedKind::Enum(id, variant)).then_some(schema)
        })
        .collect::<Vec<_>>();
    if candidates.len() <= 4 {
        let schema = builder.ins().ushr_imm_u(handle, 32);
        let mut matches = builder.ins().iconst(types::I8, 0);
        for candidate in candidates {
            let same = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, schema, candidate as i64);
            matches = builder.ins().bor(matches, same);
        }
        return matches;
    }
    let schema = tree_schema_pointer(builder, context.state, handle);
    let schema_tag = builder
        .ins()
        .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_TAG);
    let schema_id = builder
        .ins()
        .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_ID);
    let schema_variant =
        builder
            .ins()
            .load(types::I32, IMMUTABLE_MEMORY, schema, TREE_SCHEMA_VARIANT);
    let is_enum = builder.ins().icmp_imm_s(IntCC::Equal, schema_tag, 1);
    let same_id = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, schema_id, i64::from(id.0));
    let same_variant = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, schema_variant, i64::from(variant));
    let matches = builder.ins().band(is_enum, same_id);
    builder.ins().band(matches, same_variant)
}

fn emit_tree_is_variant(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    dst: Reg,
    src: Reg,
    id: EnumId,
    variant: u32,
) {
    let handle = context.regs.value(builder, src);
    let matches = emit_tree_variant_match(builder, context, handle, id, variant);
    let matches = builder.ins().uextend(types::I64, matches);
    store_reg(builder, context.regs, dst, matches, ScalarType::Bool);
}
