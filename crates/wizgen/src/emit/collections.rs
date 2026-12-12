use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Type, Value, types};

use crate::SlotTag;
use crate::calls::emit_tag_in;
use crate::dataflow::unique_reaching_assignment;
use crate::guards::ListGuard;
use crate::registers::NativeRegisters;
use crate::sign::SignFacts;
use crate::state::{STATE_FRAME_DEPTH, VIEW_CAPACITY, VIEW_DATA, VIEW_DIRTY, VIEW_LEN};
use crate::{
    BORROWED_TAGS, CLEARED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BORROWED, SLOT_INT,
    SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT,
    SLOT_OBJECT, SLOT_OPAQUE, SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, STATUS_GUARD_FAILED,
    ScalarType,
};
use wizexec::native::{BLOCK_LOAN_FRAME_SHIFT, block_loan_tag};
use wizir::code::Reg;

use super::blocks::{direct_scalar_kind_at, emit_block_release, emit_release_held};
use super::{
    EmitContext, emit_raising_helper_call, emit_state_helper_call, exit_if, fallback_if,
    store_scalar_result,
};

#[derive(Clone, Copy)]
struct BorrowClasses {
    object_like: Value,
    int_list: Value,
    shared_int_list: Value,
    int_map: Value,
    shared_int_map: Value,
    block: Value,
}

struct MapAppend {
    view: Value,
    len: Value,
    entry: Value,
    key: Value,
    value: Reg,
}

pub(super) fn emit_clone_object(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext { helpers, .. } = context;
    emit_state_helper_call(
        builder,
        context,
        pc,
        &object_aliases(context, pc, &[dst, src]),
        helpers.clone_object,
        &[i64::from(dst), i64::from(src)],
    );
}

pub(super) fn emit_borrow_reg(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext { regs, exit, .. } = context;
    let tag = regs.tag(builder, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = regs.value(builder, src);
    if dst != src && context.owners[pc][dst as usize] {
        emit_release_held(builder, context, pc, dst);
    }

    let classes = emit_borrow_source_classes(builder, tag);
    let objects = builder.create_block();
    let scalars = builder.create_block();
    let joined = builder.create_block();
    builder
        .ins()
        .brif(classes.object_like, objects, &[], scalars, &[]);

    builder.switch_to_block(objects);
    let block_tag = if context.standalone {
        let depth = builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            context.state,
            STATE_FRAME_DEPTH,
        );
        let depth = builder.ins().uextend(types::I64, depth);
        let frame = builder
            .ins()
            .ishl_imm_u(depth, i64::from(BLOCK_LOAN_FRAME_SHIFT));
        let local_loan = builder.ins().bor_imm_u(frame, block_loan_tag(0, src));
        let existing = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_BORROWED);
        let inherited = regs.raw_tag(builder, src);
        builder.ins().select(existing, inherited, local_loan)
    } else {
        builder.ins().iconst(types::I64, SLOT_BLOCK_BORROWED)
    };
    let borrowed = emit_borrowed_tag(builder, classes, block_tag);
    regs.set(builder, dst, value, borrowed);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(scalars);
    regs.set(builder, dst, value, tag);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

/// The owner holds an integer list, shared or not, of at least the length the accesses need.
pub(crate) fn emit_int_list_guard(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    guard: ListGuard,
) {
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let tag = regs.tag(builder, guard.owner);
    let list = emit_tag_in(
        builder,
        tag,
        &[SLOT_INT_LIST_OBJECT, SLOT_SHARED_INT_LIST_OBJECT],
    );
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, list, 0);
    exit_if(builder, regs, unsupported, exit, pc, STATUS_GUARD_FAILED);
    let view = regs.value(builder, guard.owner);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let too_short =
        builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, len, guard.minimum_len as i64);
    exit_if(builder, regs, too_short, exit, pc, STATUS_GUARD_FAILED);
}

pub(super) fn emit_int_list_check(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    object: Reg,
    index: Reg,
) -> (Value, Value) {
    let EmitContext {
        state,
        regs,
        exit,
        sign,
        kinds,
        ..
    } = context;
    let tag = regs.tag(builder, object);
    let unique = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let shared = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let supported = builder.ins().bor(unique, shared);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    if kinds[index as usize] != Some(ScalarType::Int) {
        let index_tag = regs.tag(builder, index);
        let unsupported = builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, index_tag, SLOT_INT);
        fallback_if(builder, regs, unsupported, exit, pc);
    }

    let view = regs.value(builder, object);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    fallback_if(builder, regs, out_of_bounds, exit, pc);

    (view, emit_view_element(builder, pointer, view, index))
}

pub(super) fn emit_int_list_read(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    index: Reg,
) {
    let EmitContext {
        state,
        regs,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    if context.fused_list_reads[pc] {
        emit_raising_helper_call(
            builder,
            context,
            pc,
            &[dst, src, index],
            helpers.list_read,
            &[
                i64::from(dst),
                i64::from(src),
                i64::from(index),
                1,
                pc as i64,
            ],
        );
        return;
    }
    if let Some(owner) = guarded_lists[pc] {
        let pointer = builder.func.dfg.value_type(state);
        let element = emit_guarded_element(builder, regs, pointer, owner, index);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), element, 0);
        store_scalar_result(builder, context, pc, dst, value, ScalarType::Int);
        return;
    }
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = regs.tag(builder, src);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let borrowed = builder.ins().bor(borrowed, shared_borrowed);
    let valid = if kinds[index as usize] == Some(ScalarType::Int) {
        borrowed
    } else {
        let index_tag = regs.tag(builder, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        builder.ins().band(borrowed, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let (view, index_value) = emit_list_bounds_branch(builder, context, pc, src, index, fast, slow);

    builder.switch_to_block(fast);
    let pointer = builder.func.dfg.value_type(state);
    let element = emit_view_element(builder, pointer, view, index_value);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), element, 0);
    store_scalar_result(builder, context, pc, dst, value, ScalarType::Int);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_raising_helper_call(
        builder,
        context,
        pc,
        &[dst, src, index],
        helpers.list_read,
        &[
            i64::from(dst),
            i64::from(src),
            i64::from(index),
            0,
            pc as i64,
        ],
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

pub(super) fn emit_int_list_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    index: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let write_helper = |builder: &mut FunctionBuilder<'_>| {
        emit_raising_helper_call(
            builder,
            context,
            pc,
            &object_aliases(context, pc, &[root, index, value]),
            helpers.write_place,
            &[pc as i64],
        );
        builder.ins().jump(joined, &[]);
    };
    // The guard licenses the bounds; sharing is the owner's tag, which every helper that can share it reloads.
    if let Some(owner) = guarded_lists[pc] {
        let tag = regs.tag(builder, owner);
        let unique = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
        builder.set_cold_block(slow);
        builder.ins().brif(unique, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let pointer = builder.func.dfg.value_type(state);
        let element = emit_guarded_element(builder, regs, pointer, owner, index);
        emit_element_store(builder, regs, element, value, joined);

        builder.switch_to_block(slow);
        write_helper(builder);
        builder.switch_to_block(joined);
        return;
    }
    let candidate = builder.create_block();
    let tag = regs.tag(builder, root);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let mut valid = owned;
    if kinds[index as usize] != Some(ScalarType::Int) {
        let index_tag = regs.tag(builder, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    if kinds[value as usize] != Some(ScalarType::Int) {
        let value_tag = regs.tag(builder, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let (view, index_value) =
        emit_list_bounds_branch(builder, context, pc, root, index, fast, slow);

    builder.switch_to_block(fast);
    let pointer = builder.func.dfg.value_type(state);
    let element = emit_view_element(builder, pointer, view, index_value);
    emit_element_store(builder, regs, element, value, joined);

    builder.switch_to_block(slow);
    write_helper(builder);
    builder.switch_to_block(joined);
}

pub(super) fn emit_int_map_write(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    root: Reg,
    key: Reg,
    value: Reg,
) {
    let EmitContext { state, regs, .. } = context;
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let dense = builder.create_block();
    let existing = builder.create_block();
    let update = builder.create_block();
    let append = builder.create_block();
    let append_ready = builder.create_block();
    let fast_done = builder.create_block();
    let joined = builder.create_block();

    let supported = emit_int_map_supported(builder, context, root, key, value);
    builder.ins().brif(supported, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = regs.value(builder, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let key_value = regs.value(builder, key);
    emit_dense_key_branch(builder, key_value, len, dense, slow);

    builder.switch_to_block(dense);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, key_value, pointer);
    let offset = builder.ins().imul_imm_s(index, 2 * size_of::<i64>() as i64);
    let entry = builder.ins().iadd(data, offset);
    let in_range = builder.ins().icmp(IntCC::UnsignedLessThan, key_value, len);
    builder.ins().brif(in_range, existing, &[], append, &[]);

    builder.switch_to_block(existing);
    let stored_key = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), entry, 0);
    let matching = builder.ins().icmp(IntCC::Equal, stored_key, key_value);
    builder.ins().brif(matching, update, &[], slow, &[]);

    builder.switch_to_block(update);
    let new_value = regs.value(builder, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    builder.ins().jump(fast_done, &[]);

    emit_map_append(
        builder,
        regs,
        MapAppend {
            view,
            len,
            entry,
            key: key_value,
            value,
        },
        [append, append_ready, slow, fast_done],
    );

    builder.switch_to_block(fast_done);
    regs.clear(builder, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_int_map_write_helper(builder, context, pc, [root, key, value]);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

pub(super) fn emit_int_list_push(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    list: Reg,
    value: Reg,
) {
    let EmitContext {
        state,
        regs,
        helpers,
        kinds,
        ..
    } = context;
    let value_is_int = kinds[value as usize] == Some(ScalarType::Int);
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();

    let list_tag = regs.tag(builder, list);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, list_tag, SLOT_INT_LIST_OBJECT);
    let valid = if value_is_int {
        owned
    } else {
        let value_tag = regs.tag(builder, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        builder.ins().band(owned, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = regs.value(builder, list);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let room = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder.ins().brif(room, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, len, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value_bits = regs.value(builder, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), value_bits, element, 0);
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    regs.clear(builder, value);
    let zero = builder.ins().iconst(types::I64, 0);
    store_scalar_result(builder, context, pc, dst, zero, ScalarType::Unit);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &object_aliases(context, pc, &[dst, list, value, list]),
        helpers.list_push,
        &[
            i64::from(dst),
            i64::from(list),
            i64::from(value),
            i64::from(list),
        ],
    );
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

pub(super) fn resize_integer(builder: &mut FunctionBuilder<'_>, value: Value, ty: Type) -> Value {
    match builder.func.dfg.value_type(value).bits().cmp(&ty.bits()) {
        std::cmp::Ordering::Less => builder.ins().uextend(ty, value),
        std::cmp::Ordering::Equal => value,
        std::cmp::Ordering::Greater => builder.ins().ireduce(ty, value),
    }
}

pub(super) fn emit_cleanup(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    plan: u32,
) {
    let EmitContext {
        regs,
        exit,
        program,
        ..
    } = context;
    let entries = &program.cleanups[plan as usize].entries;
    for drop in entries {
        let tag = regs.tag(builder, drop.slot);
        let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
        fallback_if(builder, regs, opaque, exit, pc);
    }
    for drop in entries {
        emit_release_register(builder, context, pc, drop.slot);
    }
    let zero = builder.ins().iconst(types::I64, 0);
    store_scalar_result(builder, context, pc, dst, zero, ScalarType::Unit);
}

pub(super) fn emit_release_register(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext { regs, helpers, .. } = context;
    if direct_scalar_kind_at(context, pc, reg).is_some()
        || (context.guarded_borrows.contains(&true)
            && unique_reaching_assignment(context.body, context.program, pc, reg)
                .is_some_and(|(at, _)| context.guarded_borrows[at]))
    {
        regs.clear(builder, reg);
        return;
    }
    let tag = regs.tag(builder, reg);
    let cleared = emit_tag_in(builder, tag, &CLEARED_TAGS);
    let borrowed = emit_tag_in(builder, tag, &BORROWED_TAGS);
    let cleared = builder.ins().bor(cleared, borrowed);
    let fast = builder.create_block();
    let other = builder.create_block();
    let block = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(cleared, fast, &[], other, &[]);
    builder.switch_to_block(fast);
    regs.clear(builder, reg);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(other);
    let owned_block = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
    builder.ins().brif(owned_block, block, &[], slow, &[]);
    builder.switch_to_block(block);
    let pointer = regs.value(builder, reg);
    emit_block_release(builder, context, pointer);
    regs.clear(builder, reg);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(slow);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[reg],
        helpers.release,
        &[i64::from(reg)],
    );
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

/// One comparison per tag, emitted in order.
pub(super) fn emit_tags_equal<const N: usize>(
    builder: &mut FunctionBuilder<'_>,
    tag: Value,
    tags: [i64; N],
) -> [Value; N] {
    tags.map(|expected| builder.ins().icmp_imm_s(IntCC::Equal, tag, expected))
}

/// The operands and every live register holding the same object, which the helper retags in memory.
pub(super) fn object_aliases(context: EmitContext<'_>, pc: usize, operands: &[Reg]) -> Vec<Reg> {
    let mut affected = operands.to_vec();
    for (reg, live) in context.regs.published[pc].iter().copied().enumerate() {
        let reg = reg as Reg;
        if live && context.aliasable[reg as usize] && !affected.contains(&reg) {
            affected.push(reg);
        }
    }
    affected
}

fn emit_borrow_source_classes(builder: &mut FunctionBuilder<'_>, tag: Value) -> BorrowClasses {
    let [
        object,
        borrowed,
        int_object,
        int_borrowed,
        shared_int_object,
        shared_int_borrowed,
        map_object,
        map_borrowed,
        shared_map_object,
        shared_map_borrowed,
        block_object,
        block_borrowed,
    ] = emit_tags_equal(
        builder,
        tag,
        [
            SLOT_OBJECT,
            SLOT_BORROWED,
            SLOT_INT_LIST_OBJECT,
            SLOT_INT_LIST_BORROWED,
            SLOT_SHARED_INT_LIST_OBJECT,
            SLOT_SHARED_INT_LIST_BORROWED,
            SLOT_INT_MAP_OBJECT,
            SLOT_INT_MAP_BORROWED,
            SLOT_SHARED_INT_MAP_OBJECT,
            SLOT_SHARED_INT_MAP_BORROWED,
            SLOT_BLOCK_OBJECT,
            SLOT_BLOCK_BORROWED,
        ],
    );
    let object_like = builder.ins().bor(object, borrowed);
    let int_list = builder.ins().bor(int_object, int_borrowed);
    let shared_int_list = builder.ins().bor(shared_int_object, shared_int_borrowed);
    let int_list = builder.ins().bor(int_list, shared_int_list);
    let object_like = builder.ins().bor(object_like, int_list);
    let int_map = builder.ins().bor(map_object, map_borrowed);
    let shared_int_map = builder.ins().bor(shared_map_object, shared_map_borrowed);
    let int_map = builder.ins().bor(int_map, shared_int_map);
    let object_like = builder.ins().bor(object_like, int_map);
    let block = builder.ins().bor(block_object, block_borrowed);
    let object_like = builder.ins().bor(object_like, block);
    BorrowClasses {
        object_like,
        int_list,
        shared_int_list,
        int_map,
        shared_int_map,
        block,
    }
}

fn emit_borrowed_tag(
    builder: &mut FunctionBuilder<'_>,
    classes: BorrowClasses,
    block_borrowed_tag: Value,
) -> Value {
    let BorrowClasses {
        int_list,
        shared_int_list,
        int_map,
        shared_int_map,
        block,
        ..
    } = classes;
    let borrowed = builder.ins().iconst(types::I64, SLOT_BORROWED);
    let int_borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
    let shared_int_borrowed = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
    let map_borrowed_tag = builder.ins().iconst(types::I64, SLOT_INT_MAP_BORROWED);
    let shared_map_borrowed_tag = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_INT_MAP_BORROWED);
    let int_borrowed = builder
        .ins()
        .select(shared_int_list, shared_int_borrowed, int_borrowed);
    let borrowed = builder.ins().select(int_list, int_borrowed, borrowed);
    let map_borrowed_tag =
        builder
            .ins()
            .select(shared_int_map, shared_map_borrowed_tag, map_borrowed_tag);
    let borrowed = builder.ins().select(int_map, map_borrowed_tag, borrowed);
    builder.ins().select(block, block_borrowed_tag, borrowed)
}

fn emit_list_index(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    sign: &SignFacts,
    pc: usize,
    index: Reg,
    len: Value,
) -> (Value, Value) {
    let value = regs.value(builder, index);
    let out_of_bounds = if let Some(maximum) = sign.upper_bound_at(pc, index) {
        builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, len, maximum as i64)
    } else {
        let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
        let past_end = builder
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, value, len);
        builder.ins().bor(negative, past_end)
    };
    (value, out_of_bounds)
}

fn emit_view_element(
    builder: &mut FunctionBuilder<'_>,
    pointer: Type,
    view: Value,
    index: Value,
) -> Value {
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    emit_element_at(builder, pointer, data, index)
}

fn emit_guarded_element(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    pointer: Type,
    owner: Reg,
    index: Reg,
) -> Value {
    let view = regs.value(builder, owner);
    let view = resize_integer(builder, view, pointer);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = regs.value(builder, index);
    emit_element_at(builder, pointer, data, index)
}

/// Branches to `fast` when `index` is in bounds of the list view in `object`, returning that view and the index.
fn emit_list_bounds_branch(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    object: Reg,
    index: Reg,
    fast: Block,
    slow: Block,
) -> (Value, Value) {
    let EmitContext {
        state, regs, sign, ..
    } = context;
    let view = regs.value(builder, object);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);
    (view, index_value)
}

fn emit_element_store(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    element: Value,
    value: Reg,
    joined: Block,
) {
    let new_value = regs.value(builder, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), new_value, element, 0);
    regs.clear(builder, value);
    builder.ins().jump(joined, &[]);
}

fn emit_int_map_supported(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    root: Reg,
    key: Reg,
    value: Reg,
) -> Value {
    let EmitContext { regs, kinds, .. } = context;
    let tag = regs.tag(builder, root);
    let mut supported = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    for (reg, kind) in [(key, ScalarType::Int), (value, ScalarType::Int)] {
        if kinds[reg as usize] != Some(kind) {
            let tag = regs.tag(builder, reg);
            let scalar = builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag());
            supported = builder.ins().band(supported, scalar);
        }
    }
    supported
}

fn emit_dense_key_branch(
    builder: &mut FunctionBuilder<'_>,
    key: Value,
    len: Value,
    dense: Block,
    slow: Block,
) {
    let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, key, 0);
    let past_dense = builder.ins().icmp(IntCC::UnsignedGreaterThan, key, len);
    let invalid = builder.ins().bor(negative, past_dense);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, invalid, 0);
    builder.ins().brif(ready, dense, &[], slow, &[]);
}

fn emit_map_append(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    MapAppend {
        view,
        len,
        entry,
        key: key_value,
        value,
    }: MapAppend,
    [append, append_ready, slow, fast_done]: [Block; 4],
) {
    builder.switch_to_block(append);
    let capacity = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_CAPACITY);
    let has_capacity = builder.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
    builder
        .ins()
        .brif(has_capacity, append_ready, &[], slow, &[]);

    builder.switch_to_block(append_ready);
    builder
        .ins()
        .store(MemFlagsData::trusted(), key_value, entry, 0);
    let new_value = regs.value(builder, value);
    builder.ins().store(
        MemFlagsData::trusted(),
        new_value,
        entry,
        size_of::<i64>() as i32,
    );
    let next_len = builder.ins().iadd_imm_s(len, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next_len, view, VIEW_LEN);
    let dirty = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), dirty, view, VIEW_DIRTY);
    builder.ins().jump(fast_done, &[]);
}

fn emit_int_map_write_helper(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    [root, key, value]: [Reg; 3],
) {
    let capacity = context
        .sign
        .upper_bound_at(pc, key)
        .and_then(|maximum| maximum.checked_add(1))
        .unwrap_or(0);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &object_aliases(context, pc, &[root, key, value]),
        context.helpers.map_write,
        &[
            i64::from(root),
            i64::from(key),
            i64::from(value),
            capacity as i64,
        ],
    );
}

fn emit_element_at(
    builder: &mut FunctionBuilder<'_>,
    pointer: Type,
    data: Value,
    index: Value,
) -> Value {
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    builder.ins().iadd(data, offset)
}
