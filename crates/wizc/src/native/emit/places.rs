use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{FunctionBuilder, InstBuilder, IntCC, types};

use crate::native::eligibility::{field_path, list_index, map_key, map_read_option, path_is_empty};
use crate::native::{
    SLOT_BORROWED, SLOT_INT, SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED,
    SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE, SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_TREE_BORROWED, SLOT_TREE_OBJECT, SLOT_UNINIT, ScalarKind,
};
use crate::vm::code::{Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root};

use super::collections::{
    borrow_reg, emit_clone_object, emit_int_list_check, emit_int_list_read, emit_int_list_write,
    emit_int_map_write,
};
use super::trees::{
    direct_scalar_kind_at, emit_field_path_helper, emit_tree_field_is_scalar, emit_tree_project,
};
use super::{
    EmitContext, Targets, clear_reg, emit_state_helper_call, fallback_if, load_reg, load_tag,
    lost_scalar_eligibility, store_reg, store_tagged,
};

pub(super) fn emit_place_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let program = context.program;
    if let Some((dst, src, take)) = register_copy(op) {
        copy_reg(builder, context, pc, dst, src, take);
        return targets.next(builder, pc);
    }
    match op {
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {}
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) => emit_borrow_load(builder, context, pc, dst, src),
        Op::CheckPlace(Root::Local(_), path) if path_is_empty(program, path) => {}
        Op::CheckPlace(Root::Local(root), path) => {
            let index = list_index(program, path)
                .ok_or_else(|| format!("instruction {pc} lost list-place eligibility"))?;
            emit_int_list_check(builder, context, pc, root, index);
        }
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            emit_read_path(builder, context, pc, dst, src, path)?;
            let covered = if context.fused_list_reads[pc] { 2 } else { 1 };
            return targets.continue_at(builder, pc, pc + covered);
        }
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_write(builder, context, pc, root, index, value);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-write eligibility"))?;
                emit_int_map_write(builder, context, pc, root, key, value);
            }
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) if list_index(program, path).is_some() => {
            let index = list_index(program, path).expect("an eligible list element");
            emit_list_element_load(builder, context, pc, dst, src, index);
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode,
            },
        ) if path != 0 => emit_field_load(builder, context, pc, dst, src, path, mode)?,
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
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: mode @ (OperandMode::Copy | OperandMode::Move),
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
                mode: mode @ (OperandMode::Copy | OperandMode::Move),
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
                mode: mode @ (OperandMode::Copy | OperandMode::Move),
            },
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

    let kind = direct_scalar_kind_at(context, pc, src);
    if kind.is_none() && !take {
        emit_cloning_copy(builder, context, pc, dst, src);
        return;
    }
    if let Some(kind) = kind {
        let value = load_reg(builder, regs, src);
        if take {
            clear_reg(builder, regs, src);
        }
        store_reg(builder, regs, dst, value, kind);
        return;
    }
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    let object = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OBJECT);
    let borrowed = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_BORROWED);
    let int_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let int_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_int_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let shared_int_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let int_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let int_map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_int_map_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_int_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object = builder.ins().bor(object, int_object);
    let object = builder.ins().bor(object, shared_int_object);
    let object = builder.ins().bor(object, int_map_object);
    let object = builder.ins().bor(object, shared_int_map_object);
    let object = builder.ins().bor(object, tree_object);
    let borrowed = builder.ins().bor(borrowed, int_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_borrowed);
    let borrowed = builder.ins().bor(borrowed, int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, tree_borrowed);
    let unsupported = if take {
        builder.ins().bor(unsupported, borrowed)
    } else {
        let unsupported = builder.ins().bor(unsupported, object);
        builder.ins().bor(unsupported, borrowed)
    };
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = load_reg(builder, regs, src);
    if take {
        clear_reg(builder, regs, src);
    }
    store_tagged(builder, regs, dst, value, tag);
}

fn emit_borrow_load(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext {
        regs, exit, kinds, ..
    } = context;
    if kinds[src as usize].is_some() {
        copy_reg(builder, context, pc, dst, src, false);
    } else if context.guarded_borrows[pc] {
        let view = load_reg(builder, regs, src);
        let tag = load_tag(builder, regs, src);
        let shared = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
        let shared_borrowed = builder
            .ins()
            .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
        let borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
        let borrowed = builder.ins().select(shared, shared_borrowed, borrowed);
        store_tagged(builder, regs, dst, view, borrowed);
    } else {
        borrow_reg(builder, regs, exit, pc, dst, src);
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
    let key = map_key(program, path)
        .ok_or_else(|| format!("instruction {pc} lost map-read eligibility"))?;
    let option = map_read_option(context.body, pc, dst)
        .ok_or_else(|| format!("instruction {pc} lost its option result"))?;
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[dst, src, key],
        context.helpers.map_read,
        &[dst as i64, src as i64, key as i64, option.0 as i64],
    );
    Ok(())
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
    store_reg(builder, context.regs, dst, value, ScalarKind::Int);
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
    let regs = context.regs;
    let fields = field_path(context.program, path)
        .ok_or_else(|| format!("instruction {pc} lost field eligibility"))?;
    let [Proj::Field(field)] = fields else {
        emit_field_path_helper(builder, context, pc, dst, src, path, mode);
        return Ok(());
    };
    let source_tag = load_tag(builder, regs, src);
    let tree = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    let scalar_schemas = context
        .tree_schemas
        .iter()
        .enumerate()
        .filter(|(_, schema)| {
            schema.nested == u32::MAX && *field < schema.fields && schema.scalar_field(*field)
        })
        .map(|(schema, _)| schema)
        .collect::<Vec<_>>();
    if context.body.scalar_results[pc].is_none() && !scalar_schemas.is_empty() {
        let tagged = builder.create_block();
        builder.ins().brif(tree, tagged, &[], slow, &[]);
        builder.switch_to_block(tagged);
        let handle = load_reg(builder, regs, src);
        let scalar = emit_tree_field_is_scalar(builder, context, handle, *field, &scalar_schemas);
        builder.ins().brif(scalar, slow, &[], fast, &[]);
    } else {
        builder.ins().brif(tree, fast, &[], slow, &[]);
    }
    builder.switch_to_block(fast);
    emit_tree_project(builder, context, pc, dst, src, *field);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(slow);
    emit_field_path_helper(builder, context, pc, dst, src, path, mode);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
    Ok(())
}

fn emit_cloning_copy(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let regs = context.regs;
    let cloned = builder.create_block();
    let scalar = builder.create_block();
    let joined = builder.create_block();
    let tag = load_tag(builder, regs, src);
    let scalar_tag = builder.ins().iadd_imm_s(tag, -SLOT_INT);
    let scalar_source = builder
        .ins()
        .icmp_imm_s(IntCC::UnsignedLessThan, scalar_tag, 4);
    let tree_source = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let direct_source = builder.ins().bor(scalar_source, tree_source);
    let dst_tag = load_tag(builder, regs, dst);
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
    let destination_clear = builder.ins().icmp_imm_s(IntCC::Equal, owned, 0);
    let direct_source = builder.ins().band(direct_source, destination_clear);
    builder.ins().brif(direct_source, scalar, &[], cloned, &[]);

    builder.switch_to_block(scalar);
    let value = load_reg(builder, regs, src);
    store_tagged(builder, regs, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(cloned);
    emit_clone_object(builder, context, pc, dst, src);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}
