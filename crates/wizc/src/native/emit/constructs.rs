use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::check::types::{EnumId, StructId};
use crate::check::world::Builtin;
use crate::native::SLOT_PACKED_OBJECT;
use crate::native::aggregates::{PackedKind, PackedNode};
use crate::native::calls::{NativeCall, emit_call};
use crate::native::fusion::{FusedAggregatePair, FusedStruct, FusedTreeWrapper};
use crate::native::registers::{is_builtin, list_push_writeback};
use crate::native::state::{VIEW_CAPACITY, VIEW_DATA, VIEW_DIRTY, VIEW_LEN, VIEW_ROOT};
use crate::vm::code::{Callee, Op, Reg};

use super::arithmetic::emit_count_ones;
use super::collections::{emit_int_list_push, resize_integer};
use super::places::emit_scalar_shuffle;
use super::trees::{emit_tree_construct, emit_tree_construct_schema};
use super::{
    EmitContext, Targets, emit_helper_call, emit_state_helper_call, helper_args,
    lost_scalar_eligibility,
};

#[derive(Clone, Copy)]
struct StructCall {
    dst: Reg,
    start: Reg,
    count: u32,
    id: StructId,
}

struct PackedAppend {
    view: Value,
    view_pointer: Value,
    len: Value,
    root: Value,
    next_len: Value,
}

pub(super) fn emit_call_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        helpers, program, ..
    } = context;
    match op {
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            let body = &program
                .call_body(context.body, pc, callee)
                .ok_or_else(|| format!("instruction {pc} has an invalid function"))?;
            context.direct_functions[body.0 as usize]
                .ok_or_else(|| format!("instruction {pc} lost its native target"))?;
            if program.body(*body).param_count() != count {
                return Err(format!("instruction {pc} has an invalid argument run"));
            }
            let continuation = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
            emit_call(
                builder,
                context,
                NativeCall {
                    pc,
                    dst,
                    start,
                    count,
                    target: *body,
                },
                continuation,
            );
            return Ok(());
        }
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            if !context.direct
                && let Some(fused) = context.fused_structs[pc]
            {
                emit_fused_struct(
                    builder,
                    context,
                    pc,
                    fused,
                    StructCall {
                        dst,
                        start,
                        count,
                        id,
                    },
                );
                return targets.continue_at(builder, pc, fused.next);
            }
            emit_struct_construct(builder, context, pc, dst, (start, count), id);
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            emit_variant_construct(builder, context, pc, dst, (start, count), (id, variant));
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks)
            if is_builtin(program, id, Builtin::ListPush) =>
        {
            let writeback = list_push_writeback(program, writebacks)
                .ok_or_else(|| format!("instruction {pc} lost list-push eligibility"))?;
            let value = start
                .checked_add(1)
                .ok_or_else(|| format!("instruction {pc} has an invalid argument run"))?;
            emit_int_list_push(builder, context, pc, dst, writeback, value);
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) if is_builtin(program, id, Builtin::MapNew) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst],
                helpers.map_new,
                &[i64::from(dst)],
            );
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::CountOnes) =>
        {
            emit_count_ones(builder, context, dst, start);
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::TaskJoin) =>
        {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst, start],
                helpers.task_join,
                &[i64::from(dst), i64::from(start)],
            );
        }
        _ => return Err(lost_scalar_eligibility(pc)),
    }
    targets.next(builder, pc)
}

pub(super) fn emit_variant_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    (id, variant): (EnumId, u32),
) {
    if context.direct {
        emit_tree_construct(
            builder,
            context,
            pc,
            dst,
            start,
            count,
            PackedKind::Enum(id, variant),
        );
        return;
    }
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_state_helper_call(
        builder,
        context,
        pc,
        &affected,
        context.helpers.construct_enum,
        &[
            i64::from(dst),
            i64::from(start),
            i64::from(count),
            i64::from(id.0),
            i64::from(variant),
        ],
    );
}

pub(super) fn emit_fused_tree_wrapper(
    builder: &mut FunctionBuilder<'_>,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
    fused: FusedTreeWrapper,
) -> Result<(), String> {
    let regs = context.regs;
    emit_tree_construct_schema(
        builder,
        context,
        pc,
        fused.final_dst,
        fused.start,
        fused.count,
        fused.schema,
    );
    regs.clear(builder, fused.inner_dst);
    regs.clear(builder, fused.intermediate);
    let continuation = targets
        .get(pc, pc + 3)
        .ok_or_else(|| format!("fused aggregate at {pc} falls off the end of its body"))?;
    builder.ins().jump(continuation, &[]);
    Ok(())
}

pub(super) fn emit_fused_pair(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    fused: FusedAggregatePair,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        ..
    } = context;
    let (first_tag, first_id, first_variant) = encode_packed_kind(fused.first);
    let (second_tag, second_id, second_variant) = encode_packed_kind(fused.second);
    let args = helper_args(
        builder,
        state,
        &[
            i64::from(fused.final_dst),
            i64::from(fused.source),
            i64::from(fused.first_dst),
            i64::from(fused.intermediate),
            first_tag,
            first_id,
            first_variant,
            second_tag,
            second_id,
            second_variant,
        ],
    );
    let affected = [
        fused.final_dst,
        fused.source,
        fused.first_dst,
        fused.intermediate,
    ];
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = regs.tag(builder, fused.source);
    let packed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
    builder.ins().brif(packed, candidate, &[], slow, &[]);

    let view = emit_pair_room_check(builder, context, candidate, fused, (fast, slow));

    builder.switch_to_block(fast);
    emit_pair_append(builder, context, fused, view);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_helper_call(
        builder,
        regs,
        &affected,
        helpers.construct_pair,
        &args,
        exit,
        pc,
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

fn emit_fused_struct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    fused: FusedStruct,
    StructCall {
        dst,
        start,
        count,
        id,
    }: StructCall,
) {
    debug_assert_eq!(fused.construct, dst);
    debug_assert_eq!(fused.start, start);
    debug_assert_eq!(fused.count, count);
    debug_assert_eq!(fused.id, id);
    let affected: Vec<_> = [fused.project, fused.construct, fused.local]
        .into_iter()
        .chain(start..start + count)
        .collect();
    emit_state_helper_call(
        builder,
        context,
        pc,
        &affected,
        context.helpers.construct_project,
        &[
            i64::from(fused.project),
            i64::from(fused.construct),
            i64::from(fused.local),
            i64::from(start),
            i64::from(count),
            i64::from(id.0),
            i64::from(fused.field),
        ],
    );
    if let Some(shuffle) = fused.shuffle {
        emit_scalar_shuffle(builder, context, shuffle);
    }
}

fn emit_struct_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    id: StructId,
) {
    if context.direct {
        emit_tree_construct(
            builder,
            context,
            pc,
            dst,
            start,
            count,
            PackedKind::Struct(id),
        );
        return;
    }
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_state_helper_call(
        builder,
        context,
        pc,
        &affected,
        context.helpers.construct_struct,
        &[
            i64::from(dst),
            i64::from(start),
            i64::from(count),
            i64::from(id.0),
        ],
    );
}

fn encode_packed_kind(kind: PackedKind) -> (i64, i64, i64) {
    let (tag, id, variant) = kind.parts();
    (i64::from(tag), i64::from(id), i64::from(variant))
}

fn emit_pair_room_check(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    candidate: Block,
    fused: FusedAggregatePair,
    (fast, slow): (Block, Block),
) -> PackedAppend {
    let EmitContext { state, regs, .. } = context;
    builder.switch_to_block(candidate);
    let view = regs.value(builder, fused.source);
    let pointer = builder.func.dfg.value_type(state);
    let view_pointer = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_LEN);
    let capacity = builder.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        view_pointer,
        VIEW_CAPACITY,
    );
    let root = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_ROOT);
    let next_len = builder.ins().iadd_imm_s(len, 2);
    let room = builder
        .ins()
        .icmp(IntCC::UnsignedLessThanOrEqual, next_len, capacity);
    let handle_room = builder.ins().icmp_imm_s(
        IntCC::UnsignedLessThanOrEqual,
        next_len,
        i64::from(u32::MAX),
    );
    let room = builder.ins().band(room, handle_room);
    let root_valid = builder.ins().icmp(IntCC::UnsignedLessThan, root, len);
    let room = builder.ins().band(room, root_valid);
    builder.ins().brif(room, fast, &[], slow, &[]);
    PackedAppend {
        view,
        view_pointer,
        len,
        root,
        next_len,
    }
}

fn emit_pair_append(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    fused: FusedAggregatePair,
    PackedAppend {
        view,
        view_pointer,
        len,
        root,
        next_len,
    }: PackedAppend,
) {
    let (first_tag, first_id, first_variant) = encode_packed_kind(fused.first);
    let (second_tag, second_id, second_variant) = encode_packed_kind(fused.second);
    let EmitContext { state, regs, .. } = context;
    let pointer = builder.func.dfg.value_type(state);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view_pointer, VIEW_DATA);
    let offset = resize_integer(builder, len, pointer);
    let offset = builder
        .ins()
        .imul_imm_s(offset, size_of::<PackedNode>() as i64);
    let first = builder.ins().iadd(data, offset);
    let second = builder
        .ins()
        .iadd_imm_s(first, size_of::<PackedNode>() as i64);
    let len32 = builder.ins().ireduce(types::I32, len);
    let first_child = builder.ins().ireduce(types::I32, root);
    for (node, tag, id, variant, child) in [
        (first, first_tag, first_id, first_variant, first_child),
        (second, second_tag, second_id, second_variant, len32),
    ] {
        for (offset, value) in [
            (0, builder.ins().iconst(types::I32, tag)),
            (4, builder.ins().iconst(types::I32, id)),
            (8, builder.ins().iconst(types::I32, variant)),
            (12, child),
        ] {
            builder
                .ins()
                .store(MemFlagsData::trusted(), value, node, offset);
        }
    }
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view_pointer, VIEW_LEN);
    let next_root = builder.ins().iadd_imm_s(next_len, -1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_root, view_pointer, VIEW_ROOT);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view_pointer, VIEW_DIRTY);
    regs.clear(builder, fused.source);
    regs.clear(builder, fused.first_dst);
    regs.clear(builder, fused.intermediate);
    let packed = builder.ins().iconst(types::I64, SLOT_PACKED_OBJECT);
    regs.set(builder, fused.final_dst, view, packed);
}
