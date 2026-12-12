use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{FunctionBuilder, InstBuilder, IntCC, types};

use crate::eligibility::{
    field_path, hosted_place_is_native, indexed_path, list_index, map_key, path_is_empty,
    projected_move, slice_range,
};
use crate::registers::native_regs;
use crate::{
    SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BORROWED, SLOT_INT, SLOT_INT_LIST_BORROWED,
    SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, ScalarType,
};
use wizir::code::{Mode as OperandMode, Op, Proj, Reg, Root, local_operand, local_place};

use super::blocks::{
    direct_scalar_kind_at, emit_block_field_load, emit_block_retain, emit_field_path_helper,
    emit_is_block, emit_release_held, field_path_args,
};
use super::collections::{
    emit_borrow_reg, emit_clone_object, emit_int_list_check, emit_int_list_read,
    emit_int_list_write, emit_int_map_write, emit_tags_equal, object_aliases,
};
use super::{
    EmitContext, Targets, emit_helper_call, emit_raising_helper_call, emit_state_helper_call,
    fallback_if, lost_scalar_eligibility, store_reg, store_scalar_result,
};

pub(super) fn emit_place_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let program = context.program;
    if context.loans
        && let Op::Load(_, local_operand!(src, path, OperandMode::Borrow)) = op
        && (path != 0 || context.kinds[src as usize].is_none())
    {
        let affected = projection_registers(context, pc, op);
        context.regs.spill_published(builder, pc);
        emit_raising_helper_call(
            builder,
            context,
            pc,
            &affected,
            context.helpers.cell_place,
            &[pc as i64],
        );
        return targets.next(builder, pc);
    }
    if hosted_place_is_native(op, context.body, program) {
        emit_raising_helper_call(
            builder,
            context,
            pc,
            &projection_registers(context, pc, op),
            context.helpers.cell_place,
            &[pc as i64],
        );
        return targets.next(builder, pc);
    }
    if let Some((dst, src, take)) = register_copy(op) {
        copy_reg(builder, context, pc, dst, src, take);
        return targets.next(builder, pc);
    }
    match op {
        Op::Load(dst, local_operand!(src, OperandMode::Borrow)) => {
            emit_borrow_load(builder, context, pc, dst, src);
        }
        Op::CheckPlace(Root::Local(_), path) if path_is_empty(program, path) => {}
        Op::CheckPlace(Root::Local(root), path) if field_path(program, path).is_some() => {
            let [fields, count] = field_path_args(builder, context, path);
            let args = [
                context.state,
                builder.ins().iconst(types::I32, i64::from(root)),
                fields,
                count,
            ];
            emit_helper_call(
                builder,
                context.regs,
                &[root],
                context.helpers.check_fields,
                &args,
                context.exit,
                pc,
            );
        }
        Op::CheckPlace(Root::Local(_), path)
            if context.standalone || list_index(program, path).is_none() =>
        {
            emit_indexed_place(builder, context, op, pc);
        }
        Op::CheckPlace(Root::Local(root), path) => {
            let index = list_index(program, path)
                .ok_or_else(|| format!("instruction {pc} lost list-place eligibility"))?;
            emit_int_list_check(builder, context, pc, root, index);
        }
        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) => {
            emit_read_path(builder, context, pc, dst, src, path)?;
            let covered = if context.fused_list_reads[pc] { 2 } else { 1 };
            return targets.continue_at(builder, pc, pc + covered);
        }
        Op::WritePath(
            local_place!(root, path),
            local_operand!(value, mode @ (OperandMode::Copy | OperandMode::Move)),
        ) if field_path(program, path).is_some() => {
            let [fields, count] = field_path_args(builder, context, path);
            let args = [
                context.state,
                builder.ins().iconst(types::I32, i64::from(root)),
                builder.ins().iconst(types::I32, i64::from(value)),
                fields,
                count,
                builder
                    .ins()
                    .iconst(types::I32, i64::from(mode == OperandMode::Move)),
            ];
            emit_helper_call(
                builder,
                context.regs,
                &[root, value],
                context.helpers.write_fields,
                &args,
                context.exit,
                pc,
            );
        }
        Op::WritePath(local_place!(root, path), local_operand!(value, OperandMode::Move)) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_write(builder, context, pc, root, index, value);
            } else if let Some(key) = map_key(program, path) {
                emit_int_map_write(builder, context, pc, root, key, value);
            } else {
                emit_place_write(builder, context, op, pc);
            }
        }
        Op::WritePath(..) | Op::TupleWrite(..) => emit_place_write(builder, context, op, pc),
        Op::Load(dst, local_operand!(_, path, OperandMode::Copy))
            if indexed_path(program, path).is_some()
                && (context.standalone
                    || list_index(program, path).is_none()
                    || context.kinds[dst as usize] != Some(ScalarType::Int)) =>
        {
            emit_indexed_place(builder, context, op, pc);
        }
        Op::Load(dst, local_operand!(_, path, OperandMode::Move))
            if projected_move(program, path)
                && (context.standalone
                    || list_index(program, path).is_none()
                    || context.kinds[dst as usize] != Some(ScalarType::Int)) =>
        {
            emit_indexed_place(builder, context, op, pc);
        }
        Op::Load(
            dst,
            local_operand!(
                src,
                path,
                OperandMode::Copy | OperandMode::Borrow | OperandMode::Move
            ),
        ) if list_index(program, path).is_some() => {
            let index = list_index(program, path).expect("an eligible list element");
            emit_list_element_load(builder, context, pc, dst, src, index);
        }
        Op::Load(dst, local_operand!(src, path, mode)) if path != 0 => {
            emit_field_load(builder, context, pc, dst, src, path, mode)?;
        }
        _ => return Err(lost_scalar_eligibility(pc)),
    }
    targets.next(builder, pc)
}

pub(super) fn emit_scalar_shuffle(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
) {
    let op = context.body.code[pc];
    let Some((dst, src, take)) = register_copy(op) else {
        unreachable!("fused struct projections absorb only register copies, not {op:?}")
    };
    copy_reg(builder, context, pc, dst, src, take);
}

fn register_copy(op: Op) -> Option<(Reg, Reg, bool)> {
    match op {
        Op::Assign(dst, local_operand!(src, mode @ (OperandMode::Copy | OperandMode::Move)))
        | Op::Load(dst, local_operand!(src, mode @ (OperandMode::Copy | OperandMode::Move)))
        | Op::Store(
            local_place!(dst),
            local_operand!(src, mode @ (OperandMode::Copy | OperandMode::Move)),
        ) => Some((dst, src, mode == OperandMode::Move)),
        _ => None,
    }
}

fn copy_reg(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    take: bool,
) {
    let EmitContext { regs, exit, .. } = context;

    // The destination's old block is given back only after the source is read and retained,
    // as the VM reads the operand first: the source may borrow that block.
    let releases_dst = dst != src && direct_scalar_kind_at(context, pc, dst).is_none();
    let kind = direct_scalar_kind_at(context, pc, src);
    if kind.is_none() && !take {
        emit_cloning_copy(builder, context, pc, dst, src, releases_dst);
        return;
    }
    if let Some(kind) = kind {
        let value = regs.value(builder, src);
        if take {
            regs.clear(builder, src);
        }
        if releases_dst {
            emit_release_held(builder, context, pc, dst);
        }
        store_reg(builder, regs, dst, value, kind);
        return;
    }
    let tag = regs.tag(builder, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    let unsupported = emit_tags_equal(
        builder,
        tag,
        [
            SLOT_BORROWED,
            SLOT_INT_LIST_BORROWED,
            SLOT_SHARED_INT_LIST_BORROWED,
            SLOT_INT_MAP_BORROWED,
            SLOT_SHARED_INT_MAP_BORROWED,
        ],
    )
    .into_iter()
    .fold(unsupported, |unsupported, borrowed| {
        builder.ins().bor(unsupported, borrowed)
    });
    let unsupported = if context.standalone {
        unsupported
    } else {
        let borrowed = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_BORROWED);
        builder.ins().bor(unsupported, borrowed)
    };
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = regs.value(builder, src);
    let tag = regs.raw_tag(builder, src);
    regs.clear(builder, src);
    if releases_dst {
        emit_release_held(builder, context, pc, dst);
    }
    regs.set(builder, dst, value, tag);
}

fn emit_borrow_load(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext { regs, kinds, .. } = context;
    if kinds[src as usize].is_some() {
        copy_reg(builder, context, pc, dst, src, false);
    } else if context.guarded_borrows[pc] {
        let view = regs.value(builder, src);
        let tag = regs.tag(builder, src);
        let shared = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
        let shared_borrowed = builder
            .ins()
            .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
        let borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
        let borrowed = builder.ins().select(shared, shared_borrowed, borrowed);
        if dst != src && context.owners[pc][dst as usize] {
            emit_release_held(builder, context, pc, dst);
        }
        regs.set(builder, dst, view, borrowed);
    } else {
        emit_borrow_reg(builder, context, pc, dst, src);
    }
}

fn emit_read_path(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    path: u32,
) -> Result<(), String> {
    let program = context.program;
    if let Some(index) = list_index(program, path) {
        emit_int_list_read(builder, context, pc, dst, src, index);
        return Ok(());
    }
    if let Some(range) = slice_range(program, path) {
        emit_raising_helper_call(
            builder,
            context,
            pc,
            &object_aliases(context, pc, &[dst, src, range]),
            context.helpers.slice,
            &[i64::from(dst), i64::from(src), i64::from(range), pc as i64],
        );
        return Ok(());
    }
    let key = map_key(program, path)
        .ok_or_else(|| format!("instruction {pc} lost map-read eligibility"))?;
    let option = program.world.option;
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[dst, src, key],
        context.helpers.map_read,
        &[
            i64::from(dst),
            i64::from(src),
            i64::from(key),
            i64::from(option.0),
        ],
    );
    Ok(())
}

fn projection_registers(context: EmitContext<'_>, pc: usize, op: Op) -> Vec<Reg> {
    let registers = native_regs(op, context.program);
    // A slice can turn the packed list shared through a borrow of its owner.
    if let Op::ReadPath(_, operand) | Op::Load(_, operand) = op
        && matches!(
            context.program.paths[operand.place.path as usize].first(),
            Some(Proj::Slice(_))
        )
    {
        return object_aliases(context, pc, &registers);
    }
    registers
}

fn emit_indexed_place(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    op: Op,
    pc: usize,
) {
    emit_raising_helper_call(
        builder,
        context,
        pc,
        &projection_registers(context, pc, op),
        context.helpers.indexed_place,
        &[pc as i64],
    );
}

fn emit_place_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    op: Op,
    pc: usize,
) {
    emit_raising_helper_call(
        builder,
        context,
        pc,
        &native_regs(op, context.program),
        context.helpers.write_place,
        &[pc as i64],
    );
}

fn emit_list_element_load(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    index: Reg,
) {
    let (_, element) = emit_int_list_check(builder, context, pc, src, index);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), element, 0);
    store_scalar_result(builder, context, pc, dst, value, ScalarType::Int);
}

fn emit_field_load(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    path: u32,
    mode: OperandMode,
) -> Result<(), String> {
    let fields = field_path(context.program, path)
        .ok_or_else(|| format!("instruction {pc} lost field eligibility"))?;
    let [Proj::Field(field)] = fields else {
        emit_field_path_helper(builder, context, pc, dst, src, path, mode);
        return Ok(());
    };
    emit_block_field_load(builder, context, pc, dst, src, path, *field, mode);
    Ok(())
}

fn emit_cloning_copy(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    releases_dst: bool,
) {
    let regs = context.regs;
    let cloned = builder.create_block();
    let scalar = builder.create_block();
    let joined = builder.create_block();
    let tag = regs.tag(builder, src);
    let scalar_tag = builder.ins().iadd_imm_s(tag, -SLOT_INT);
    let scalar_source = builder
        .ins()
        .icmp_imm_s(IntCC::UnsignedLessThan, scalar_tag, 4);
    let block_source = emit_is_block(builder, tag);
    let direct_source = builder.ins().bor(scalar_source, block_source);
    let dst_tag = regs.tag(builder, dst);
    let generic_object = builder.ins().icmp_imm_s(IntCC::Equal, dst_tag, SLOT_OBJECT);
    let int_list = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_LIST_OBJECT);
    let shared_int_list =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_LIST_OBJECT);
    let int_map = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_MAP_OBJECT);
    let shared_int_map =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_MAP_OBJECT);
    let owned = builder.ins().bor(generic_object, int_list);
    let owned = builder.ins().bor(owned, shared_int_list);
    let owned = builder.ins().bor(owned, int_map);
    let owned = builder.ins().bor(owned, shared_int_map);
    let owned = if releases_dst {
        owned
    } else {
        let block = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_BLOCK_OBJECT);
        builder.ins().bor(owned, block)
    };
    let destination_clear = builder.ins().icmp_imm_s(IntCC::Equal, owned, 0);
    let direct_source = builder.ins().band(direct_source, destination_clear);
    builder.ins().brif(direct_source, scalar, &[], cloned, &[]);

    builder.switch_to_block(scalar);
    let value = regs.value(builder, src);
    let copied_block = builder.create_block();
    let copied_scalar = builder.create_block();
    builder
        .ins()
        .brif(block_source, copied_block, &[], copied_scalar, &[]);
    builder.switch_to_block(copied_block);
    emit_block_retain(builder, context.state, value);
    if releases_dst {
        emit_release_held(builder, context, pc, dst);
    }
    let owned_block = builder
        .ins()
        .iconst(cranelift::prelude::types::I64, SLOT_BLOCK_OBJECT);
    regs.set(builder, dst, value, owned_block);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(copied_scalar);
    if releases_dst {
        emit_release_held(builder, context, pc, dst);
    }
    regs.set(builder, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(cloned);
    emit_clone_object(builder, context, pc, dst, src);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}
