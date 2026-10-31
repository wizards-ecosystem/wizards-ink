use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Type, Value, types};

use crate::native::calls::emit_tag_in;
use crate::native::dataflow::unique_reaching_assignment;
use crate::native::guards::ListGuard;
use crate::native::registers::NativeRegisters;
use crate::native::sign::SignFacts;
use crate::native::state::{VIEW_CAPACITY, VIEW_DATA, VIEW_DIRTY, VIEW_LEN};
use crate::native::{
    BORROWED_TAGS, CLEARED_TAGS, SLOT_BORROWED, SLOT_INT, SLOT_INT_LIST_BORROWED,
    SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_PACKED_BORROWED, SLOT_PACKED_OBJECT, SLOT_SHARED_INT_LIST_BORROWED,
    SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT,
    SLOT_SHARED_PACKED_BORROWED, SLOT_SHARED_PACKED_OBJECT, SLOT_TREE_BORROWED, SLOT_TREE_OBJECT,
    SLOT_UNINIT, STATUS_GUARD_FAILED, ScalarKind,
};
use crate::vm::code::Reg;

use super::trees::direct_scalar_kind_at;
use super::{
    EmitContext, clear_reg, emit_state_helper_call, exit_if, fallback_if, load_reg, load_tag,
    store_reg, store_tagged,
};

#[derive(Clone, Copy)]
struct BorrowClasses {
    object_like: Value,
    int_list: Value,
    shared_int_list: Value,
    int_map: Value,
    shared_map: Value,
    packed: Value,
    shared_packed: Value,
    tree: Value,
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
        &[dst as i64, src as i64],
    );
}

pub(super) fn borrow_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
    fallback_if(builder, regs, unsupported, exit, pc);

    let classes = classify_borrow_source(builder, tag);
    let objects = builder.create_block();
    let scalars = builder.create_block();
    let joined = builder.create_block();
    builder
        .ins()
        .brif(classes.object_like, objects, &[], scalars, &[]);

    builder.switch_to_block(objects);
    let handle = load_reg(builder, regs, src);
    let borrowed = emit_borrowed_tag(builder, classes);
    store_tagged(builder, regs, dst, handle, borrowed);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(scalars);
    let value = load_reg(builder, regs, src);
    store_tagged(builder, regs, dst, value, tag);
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
    let tag = load_tag(builder, regs, guard.owner);
    let list = emit_tag_in(
        builder,
        tag,
        &[SLOT_INT_LIST_OBJECT, SLOT_SHARED_INT_LIST_OBJECT],
    );
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, list, 0);
    exit_if(builder, regs, unsupported, exit, pc, STATUS_GUARD_FAILED);
    let view = load_reg(builder, regs, guard.owner);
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
    let tag = load_tag(builder, regs, object);
    let unique = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let shared = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
    let supported = builder.ins().bor(unique, shared);
    let unsupported = builder.ins().icmp_imm_s(IntCC::Equal, supported, 0);
    fallback_if(builder, regs, unsupported, exit, pc);

    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let unsupported = builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, index_tag, SLOT_INT);
        fallback_if(builder, regs, unsupported, exit, pc);
    }

    let view = load_reg(builder, regs, object);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    fallback_if(builder, regs, out_of_bounds, exit, pc);

    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let index = resize_integer(builder, index, pointer);
    let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
    (view, builder.ins().iadd(data, offset))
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
        sign,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    if context.fused_list_reads[pc] {
        emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src, index],
            helpers.list_read,
            &[dst as i64, src as i64, index as i64, 1],
        );
        return;
    }
    if let Some(owner) = guarded_lists[pc] {
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let value = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), element, 0);
        store_reg(builder, regs, dst, value, ScalarKind::Int);
        return;
    }
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let tag = load_tag(builder, regs, src);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_BORROWED);
    let shared_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_BORROWED);
    let borrowed = builder.ins().bor(borrowed, shared_borrowed);
    let valid = if kinds[index as usize] == Some(ScalarKind::Int) {
        borrowed
    } else {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        builder.ins().band(borrowed, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, src);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let value = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), element, 0);
    store_reg(builder, regs, dst, value, ScalarKind::Int);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[dst, src, index],
        helpers.list_read,
        &[dst as i64, src as i64, index as i64, 0],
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
        sign,
        guarded_lists,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();
    let write_helper = |builder: &mut FunctionBuilder<'_>| {
        emit_state_helper_call(
            builder,
            context,
            pc,
            &object_aliases(context, pc, &[root, index, value]),
            helpers.list_write,
            &[root as i64, index as i64, value as i64],
        );
        builder.ins().jump(joined, &[]);
    };
    // The guard licenses the bounds; sharing is the owner's tag, which every helper that can share it reloads.
    if let Some(owner) = guarded_lists[pc] {
        let tag = load_tag(builder, regs, owner);
        let unique = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
        builder.set_cold_block(slow);
        builder.ins().brif(unique, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let view = load_reg(builder, regs, owner);
        let pointer = builder.func.dfg.value_type(state);
        let view = resize_integer(builder, view, pointer);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
        let index = load_reg(builder, regs, index);
        let index = resize_integer(builder, index, pointer);
        let offset = builder.ins().imul_imm_s(index, size_of::<i64>() as i64);
        let element = builder.ins().iadd(data, offset);
        let new_value = load_reg(builder, regs, value);
        builder
            .ins()
            .store(MemFlagsData::trusted(), new_value, element, 0);
        clear_reg(builder, regs, value);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(slow);
        write_helper(builder);
        builder.switch_to_block(joined);
        return;
    }
    let candidate = builder.create_block();
    let tag = load_tag(builder, regs, root);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_LIST_OBJECT);
    let mut valid = owned;
    if kinds[index as usize] != Some(ScalarKind::Int) {
        let index_tag = load_tag(builder, regs, index);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, index_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    if kinds[value as usize] != Some(ScalarKind::Int) {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        valid = builder.ins().band(valid, integer);
    }
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let (index_value, out_of_bounds) = emit_list_index(builder, regs, sign, pc, index, len);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, out_of_bounds, 0);
    builder.ins().brif(ready, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let data = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, VIEW_DATA);
    let offset = resize_integer(builder, index_value, pointer);
    let offset = builder.ins().imul_imm_s(offset, size_of::<i64>() as i64);
    let element = builder.ins().iadd(data, offset);
    let new_value = load_reg(builder, regs, value);
    builder
        .ins()
        .store(MemFlagsData::trusted(), new_value, element, 0);
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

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
    let EmitContext {
        state,
        regs,
        sign,
        helpers,
        kinds,
        ..
    } = context;
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let dense = builder.create_block();
    let existing = builder.create_block();
    let update = builder.create_block();
    let append = builder.create_block();
    let append_ready = builder.create_block();
    let fast_done = builder.create_block();
    let joined = builder.create_block();

    let tag = load_tag(builder, regs, root);
    let mut supported = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    for (reg, kind) in [(key, ScalarKind::Int), (value, ScalarKind::Int)] {
        if kinds[reg as usize] != Some(kind) {
            let tag = load_tag(builder, regs, reg);
            let scalar = builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag());
            supported = builder.ins().band(supported, scalar);
        }
    }
    builder.ins().brif(supported, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, root);
    let pointer = builder.func.dfg.value_type(state);
    let view = resize_integer(builder, view, pointer);
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), view, VIEW_LEN);
    let key_value = load_reg(builder, regs, key);
    let negative = builder
        .ins()
        .icmp_imm_s(IntCC::SignedLessThan, key_value, 0);
    let past_dense = builder
        .ins()
        .icmp(IntCC::UnsignedGreaterThan, key_value, len);
    let invalid = builder.ins().bor(negative, past_dense);
    let ready = builder.ins().icmp_imm_s(IntCC::Equal, invalid, 0);
    builder.ins().brif(ready, dense, &[], slow, &[]);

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
    let new_value = load_reg(builder, regs, value);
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
    clear_reg(builder, regs, value);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    let capacity = sign
        .upper_bound_at(pc, key)
        .and_then(|maximum| maximum.checked_add(1))
        .unwrap_or(0);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &object_aliases(context, pc, &[root, key, value]),
        helpers.map_write,
        &[root as i64, key as i64, value as i64, capacity as i64],
    );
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
    writeback: Reg,
) {
    let EmitContext {
        state,
        regs,
        helpers,
        kinds,
        ..
    } = context;
    let value_is_int = kinds[value as usize] == Some(ScalarKind::Int);
    let slow = builder.create_block();
    let candidate = builder.create_block();
    let fast = builder.create_block();
    let joined = builder.create_block();

    let list_tag = load_tag(builder, regs, list);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, list_tag, SLOT_INT_LIST_OBJECT);
    let valid = if value_is_int {
        owned
    } else {
        let value_tag = load_tag(builder, regs, value);
        let integer = builder.ins().icmp_imm_s(IntCC::Equal, value_tag, SLOT_INT);
        builder.ins().band(owned, integer)
    };
    builder.ins().brif(valid, candidate, &[], slow, &[]);

    builder.switch_to_block(candidate);
    let view = load_reg(builder, regs, list);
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
    let value_bits = load_reg(builder, regs, value);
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
    if list != writeback {
        clear_reg(builder, regs, list);
        let object = builder.ins().iconst(types::I64, SLOT_INT_LIST_OBJECT);
        store_tagged(builder, regs, writeback, view, object);
    }
    clear_reg(builder, regs, value);
    let zero = builder.ins().iconst(types::I64, 0);
    store_reg(builder, regs, dst, zero, ScalarKind::Unit);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(slow);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &object_aliases(context, pc, &[dst, list, value, writeback]),
        helpers.list_push,
        &[dst as i64, list as i64, value as i64, writeback as i64],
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
    for drop in &program.cleanups[plan as usize].entries {
        let tag = load_tag(builder, regs, drop.slot);
        let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
        fallback_if(builder, regs, opaque, exit, pc);
    }
    for drop in &program.cleanups[plan as usize].entries {
        emit_release_register(builder, context, pc, drop.slot);
    }
    let zero = builder.ins().iconst(types::I64, 0);
    store_reg(builder, regs, dst, zero, ScalarKind::Unit);
    store_reg(builder, regs, dst, zero, ScalarKind::Unit);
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
        clear_reg(builder, regs, reg);
        return;
    }
    let tag = load_tag(builder, regs, reg);
    let cleared = emit_tag_in(builder, tag, &CLEARED_TAGS);
    let borrowed = emit_tag_in(builder, tag, &BORROWED_TAGS);
    let cleared = builder.ins().bor(cleared, borrowed);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(cleared, fast, &[], slow, &[]);
    builder.switch_to_block(fast);
    clear_reg(builder, regs, reg);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(slow);
    emit_state_helper_call(builder, context, pc, &[reg], helpers.release, &[reg as i64]);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

/// The operands and every live register holding the same object, which the helper retags in memory.
fn object_aliases(context: EmitContext<'_>, pc: usize, operands: &[Reg]) -> Vec<Reg> {
    let mut affected = operands.to_vec();
    for (reg, live) in context.regs.published[pc].iter().copied().enumerate() {
        let reg = reg as Reg;
        if live && context.aliasable[reg as usize] && !affected.contains(&reg) {
            affected.push(reg);
        }
    }
    affected
}

fn classify_borrow_source(builder: &mut FunctionBuilder<'_>, tag: Value) -> BorrowClasses {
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
    let map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let packed_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
    let packed_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_BORROWED);
    let shared_packed_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_PACKED_OBJECT);
    let shared_packed_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_PACKED_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object_like = builder.ins().bor(object, borrowed);
    let int_list = builder.ins().bor(int_object, int_borrowed);
    let shared_int_list = builder.ins().bor(shared_int_object, shared_int_borrowed);
    let int_list = builder.ins().bor(int_list, shared_int_list);
    let object_like = builder.ins().bor(object_like, int_list);
    let int_map = builder.ins().bor(map_object, map_borrowed);
    let shared_map = builder.ins().bor(shared_map_object, shared_map_borrowed);
    let int_map = builder.ins().bor(int_map, shared_map);
    let object_like = builder.ins().bor(object_like, int_map);
    let packed = builder.ins().bor(packed_object, packed_borrowed);
    let shared_packed = builder
        .ins()
        .bor(shared_packed_object, shared_packed_borrowed);
    let packed = builder.ins().bor(packed, shared_packed);
    let object_like = builder.ins().bor(object_like, packed);
    let tree = builder.ins().bor(tree_object, tree_borrowed);
    let object_like = builder.ins().bor(object_like, tree);
    BorrowClasses {
        object_like,
        int_list,
        shared_int_list,
        int_map,
        shared_map,
        packed,
        shared_packed,
        tree,
    }
}

fn emit_borrowed_tag(builder: &mut FunctionBuilder<'_>, classes: BorrowClasses) -> Value {
    let BorrowClasses {
        int_list,
        shared_int_list,
        int_map,
        shared_map,
        packed,
        shared_packed,
        tree,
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
    let packed_borrowed_tag = builder.ins().iconst(types::I64, SLOT_PACKED_BORROWED);
    let shared_packed_borrowed_tag = builder
        .ins()
        .iconst(types::I64, SLOT_SHARED_PACKED_BORROWED);
    let tree_borrowed_tag = builder.ins().iconst(types::I64, SLOT_TREE_BORROWED);
    let int_borrowed = builder
        .ins()
        .select(shared_int_list, shared_int_borrowed, int_borrowed);
    let borrowed = builder.ins().select(int_list, int_borrowed, borrowed);
    let map_borrowed_tag =
        builder
            .ins()
            .select(shared_map, shared_map_borrowed_tag, map_borrowed_tag);
    let borrowed = builder.ins().select(int_map, map_borrowed_tag, borrowed);
    let packed_borrowed_tag = builder.ins().select(
        shared_packed,
        shared_packed_borrowed_tag,
        packed_borrowed_tag,
    );
    let borrowed = builder.ins().select(packed, packed_borrowed_tag, borrowed);
    builder.ins().select(tree, tree_borrowed_tag, borrowed)
}

fn emit_list_index(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    sign: &SignFacts,
    pc: usize,
    index: Reg,
    len: Value,
) -> (Value, Value) {
    let value = load_reg(builder, regs, index);
    let out_of_bounds = match sign.upper_bound_at(pc, index) {
        Some(maximum) => {
            builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedLessThanOrEqual, len, maximum as i64)
        }
        None => {
            let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
            let past_end = builder
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, value, len);
            builder.ins().bor(negative, past_end)
        }
    };
    (value, out_of_bounds)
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
    let new_value = load_reg(builder, regs, value);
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
