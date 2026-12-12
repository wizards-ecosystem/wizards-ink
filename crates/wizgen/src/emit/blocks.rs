use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::SlotTag;
use crate::aggregates::Shape;
use crate::calls::emit_tag_in;
use crate::dataflow::unique_reaching_assignment;
use crate::guarded_returns::DirectPredicate;
use crate::preparation::scalar_kind_at;
use crate::state::{STATE_RELEASES, STATE_RETAINS};
use crate::{OWNED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, ScalarType};
use wizexec::interp::heap::{
    BLOCK_COUNT_MASK, BLOCK_ENUM, BLOCK_FIELDS, BLOCK_ID, BLOCK_IMMORTAL, BLOCK_KIND, BLOCK_LEN,
    BLOCK_REACH_MASK, BLOCK_VARIANT, BLOCK_WORD,
};
use wizexec::interp::value::{Block, VALUE_PAYLOAD, VALUE_SIZE, value_kind};
use wizir::code::{Callee, Mode as OperandMode, Op, Reg, local_operand, local_place};
use wizir::ids::EnumId;

use super::{
    EmitContext, emit_helper_call, emit_register_helper_call, emit_state_helper_call, store_reg,
    store_scalar_result,
};

/// The value kind byte of a scalar compiled code reads from a field in place.
fn inline_kind(kind: ScalarType) -> Option<u8> {
    Some(match kind {
        ScalarType::Int => value_kind::INT,
        ScalarType::Float => value_kind::FLOAT,
        ScalarType::Bool => value_kind::BOOL,
        ScalarType::Unit => value_kind::UNIT,
        ScalarType::Fixed(_) | ScalarType::Raw(_) => return None,
    })
}

fn field_offsets(field: u32) -> Option<(i32, i32)> {
    let at = BLOCK_FIELDS.checked_add(i32::try_from(u64::from(field) * VALUE_SIZE as u64).ok()?)?;
    Some((at, at.checked_add(VALUE_PAYLOAD as i32)?))
}

/// A field of the block in `src` read in place, or the field helper when the block or field does not fit.
#[expect(clippy::too_many_arguments, reason = "one projection's operands")]
pub(super) fn emit_block_field_load(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    path: u32,
    field: u32,
    mode: OperandMode,
) {
    let Some((at, payload)) = field_offsets(field) else {
        emit_field_path_helper(builder, context, pc, dst, src, path, mode);
        return;
    };
    let result = context.body.typing.result_kind(pc);
    let expected = match result.map(inline_kind) {
        Some(Some(kind)) => Some(kind),
        Some(None) => {
            emit_field_path_helper(builder, context, pc, dst, src, path, mode);
            return;
        }
        None => None,
    };
    let regs = context.regs;
    let tag = regs.tag(builder, src);
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
    let source = if mode == OperandMode::Move {
        owned
    } else {
        let borrowed = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_BORROWED);
        builder.ins().bor(owned, borrowed)
    };
    let bounds = builder.create_block();
    let kind_check = builder.create_block();
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(source, bounds, &[], slow, &[]);

    builder.switch_to_block(bounds);
    let block = regs.value(builder, src);
    let len = builder
        .ins()
        .load(types::I32, MemFlagsData::trusted(), block, BLOCK_LEN);
    let inside = builder
        .ins()
        .icmp_imm_u(IntCC::UnsignedGreaterThan, len, i64::from(field));
    builder.ins().brif(inside, kind_check, &[], slow, &[]);

    builder.switch_to_block(kind_check);
    let kind = builder
        .ins()
        .load(types::I8, MemFlagsData::trusted(), block, at);
    let fits = emit_expected_kind(builder, kind, expected);
    builder.ins().brif(fits, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let field_block = (result.is_none()).then(|| {
        builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), block, payload)
    });
    if let Some(field_block) = field_block {
        match mode {
            OperandMode::Move => emit_block_take(builder, context, block, at, field_block),
            // A lent field is retained: a borrowed register must name the register whose
            // count keeps its block alive, and a field's block has no register of its own.
            OperandMode::Copy | OperandMode::Borrow => {
                emit_block_retain(builder, context, field_block);
            }
        }
    }
    let scalar = result.map(|scalar| {
        let value = match scalar {
            ScalarType::Bool => {
                let byte = builder
                    .ins()
                    .load(types::I8, MemFlagsData::trusted(), block, payload);
                builder.ins().uextend(types::I64, byte)
            }
            ScalarType::Unit => builder.ins().iconst(types::I64, 0),
            _ => builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), block, payload),
        };
        (value, scalar)
    });
    emit_release_held(builder, context, pc, dst);
    match (scalar, field_block) {
        (Some((value, scalar)), _) => store_reg(builder, regs, dst, value, scalar),
        (None, Some(field_block)) => {
            let tag = builder.ins().iconst(types::I64, SLOT_BLOCK_OBJECT);
            regs.set(builder, dst, field_block, tag);
        }
        (None, None) => unreachable!("a projection is a scalar or a block"),
    }
    builder.ins().jump(joined, &[]);
    emit_field_slow_path(builder, context, (pc, dst, src, path, mode), slow, joined);
}

/// What a register owns, given back before the register is overwritten, as the VM drops a
/// slot's old value.
pub(super) fn emit_release_held(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let regs = context.regs;
    let tag = regs.tag(builder, reg);
    let owned_block = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
    let owned = emit_tag_in(builder, tag, &OWNED_TAGS);
    let block = builder.create_block();
    let other = builder.create_block();
    let object = builder.create_block();
    let released = builder.create_block();
    builder.ins().brif(owned_block, block, &[], other, &[]);
    builder.switch_to_block(block);
    let pointer = regs.value(builder, reg);
    emit_block_release(builder, context, pointer);
    regs.clear(builder, reg);
    builder.ins().jump(released, &[]);
    builder.switch_to_block(other);
    builder.ins().brif(owned, object, &[], released, &[]);
    builder.switch_to_block(object);
    emit_state_helper_call(
        builder,
        context,
        pc,
        &[reg],
        context.helpers.release,
        &[i64::from(reg)],
    );
    builder.ins().jump(released, &[]);
    builder.switch_to_block(released);
}

fn emit_field_slow_path(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    (pc, dst, src, path, mode): (usize, Reg, Reg, u32, OperandMode),
    slow: cranelift::prelude::Block,
    joined: cranelift::prelude::Block,
) {
    builder.switch_to_block(slow);
    emit_field_path_helper(builder, context, pc, dst, src, path, mode);
    builder.ins().jump(joined, &[]);
    builder.switch_to_block(joined);
}

/// Whether a field's kind byte is the scalar kind the projection reads in place, or else a block.
fn emit_expected_kind(builder: &mut FunctionBuilder<'_>, kind: Value, scalar: Option<u8>) -> Value {
    if let Some(expected) = scalar {
        return builder
            .ins()
            .icmp_imm_s(IntCC::Equal, kind, i64::from(expected));
    }
    let structure = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, kind, i64::from(value_kind::STRUCT));
    let enumeration = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, kind, i64::from(value_kind::ENUM));
    builder.ins().bor(structure, enumeration)
}

/// A move out of a block nothing else holds leaves `Unit` in the field and forgets the block's
/// cached reach, as `make_mut` does; a shared one is copied.
fn emit_block_take(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    block: Value,
    at: i32,
    field_block: Value,
) {
    let word = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), block, BLOCK_WORD);
    let count = builder.ins().band_imm_u(word, BLOCK_COUNT_MASK);
    let unique = builder.ins().icmp_imm_s(IntCC::Equal, count, 1);
    let take = builder.create_block();
    let share = builder.create_block();
    let taken = builder.create_block();
    builder.ins().brif(unique, take, &[], share, &[]);

    builder.switch_to_block(take);
    let unit = builder.ins().iconst(types::I8, i64::from(value_kind::UNIT));
    builder
        .ins()
        .store(MemFlagsData::trusted(), unit, block, at);
    let forgotten = builder.ins().band_imm_u(word, !BLOCK_REACH_MASK);
    builder
        .ins()
        .store(MemFlagsData::trusted(), forgotten, block, BLOCK_WORD);
    builder.ins().jump(taken, &[]);

    builder.switch_to_block(share);
    emit_block_retain(builder, context, field_block);
    builder.ins().jump(taken, &[]);

    builder.switch_to_block(taken);
}

/// One more count on a block; an immortal block, which other threads read, is never written.
pub(super) fn emit_block_retain(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    block: Value,
) {
    let word = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), block, BLOCK_WORD);
    let immortal = builder.ins().icmp_imm_s(IntCC::Equal, word, BLOCK_IMMORTAL);
    let increment = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(immortal, joined, &[], increment, &[]);

    builder.switch_to_block(increment);
    let counted = builder.ins().iadd_imm_s(word, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), counted, block, BLOCK_WORD);
    emit_count(builder, context, STATE_RETAINS);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

/// One count less on a block; the last one hands the block to the runtime, which drains it.
pub(crate) fn emit_block_release(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    block: Value,
) {
    let word = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), block, BLOCK_WORD);
    let immortal = builder.ins().icmp_imm_s(IntCC::Equal, word, BLOCK_IMMORTAL);
    let count = builder.ins().band_imm_u(word, BLOCK_COUNT_MASK);
    let last = builder.ins().icmp_imm_s(IntCC::Equal, count, 1);
    let mortal = builder.create_block();
    let free = builder.create_block();
    let decrement = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(immortal, joined, &[], mortal, &[]);

    builder.switch_to_block(mortal);
    builder.ins().brif(last, free, &[], decrement, &[]);

    builder.switch_to_block(free);
    builder.ins().call(context.helpers.block_release, &[block]);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(decrement);
    let word = builder.ins().iadd_imm_s(word, -1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), word, block, BLOCK_WORD);
    emit_count(builder, context, STATE_RELEASES);
    builder.ins().jump(joined, &[]);

    builder.switch_to_block(joined);
}

/// One inline count operation for the runtime's counters, which only a hosted run can turn on.
fn emit_count(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, offset: i32) {
    if context.standalone {
        return;
    }
    let total = builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), context.state, offset);
    let total = builder.ins().iadd_imm_s(total, 1);
    builder
        .ins()
        .store(MemFlagsData::trusted(), total, context.state, offset);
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
    let [fields, count] = field_path_args(builder, context, path);
    let args = [
        context.state,
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(src)),
        fields,
        count,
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

pub(super) fn field_path_args(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    path: u32,
) -> [Value; 2] {
    let (data, count) = context.field_paths[&path];
    let pointer = builder.func.dfg.value_type(context.state);
    [
        builder.ins().symbol_value(pointer, data),
        builder.ins().iconst(types::I32, i64::from(count)),
    ]
}

/// A construction: a field-less variant is the process's one block of it; any other is built
/// by the construction helper from the register window, in a direct frame too.
pub(super) fn emit_block_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    shape: Shape,
) {
    let (kind, id, variant) = shape.parts();
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        body,
        ..
    } = context;
    if count == 0 && !context.standalone {
        if context.owners[pc][dst as usize] {
            emit_release_held(builder, context, pc, dst);
        }
        let value = builder
            .ins()
            .iconst(types::I64, Block::fieldless_raw(kind, id, variant));
        let tag = builder.ins().iconst(types::I64, SLOT_BLOCK_OBJECT);
        regs.set(builder, dst, value, tag);
        return;
    }
    let args = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, i64::from(body.registers)),
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(start)),
        builder.ins().iconst(types::I32, i64::from(count)),
        builder.ins().iconst(types::I32, i64::from(kind)),
        builder.ins().iconst(types::I32, i64::from(id)),
        builder.ins().iconst(types::I32, i64::from(variant)),
    ];
    let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
    emit_register_helper_call(
        builder,
        regs,
        &affected,
        helpers.block_construct,
        &args,
        exit,
        pc,
    );
}

pub(crate) fn emit_direct_predicate(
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
            let block = emit_is_block(builder, tag);
            let read_header = builder.create_block();
            let joined = builder.create_block();
            let result = builder.append_block_param(joined, types::I8);
            let not_block = builder.ins().iconst(types::I8, 0);
            builder
                .ins()
                .brif(block, read_header, &[], joined, &[not_block.into()]);

            builder.switch_to_block(read_header);
            let pointer = regs.value(builder, source);
            let matches = emit_block_variant_match(builder, pointer, id, variant);
            builder.ins().jump(joined, &[matches.into()]);

            builder.switch_to_block(joined);
            result
        }
    }
}

pub(crate) fn direct_scalar_kind_at(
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
        if let Some(kind) = context.body.typing.result_kind(pc) {
            return Some(kind);
        }
        match op {
            Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                let body = context.program.callee_body(callee)?;
                return context
                    .program
                    .types
                    .rep(context.program.body(body).result)
                    .scalar();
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
    let block = emit_is_block(builder, source_tag);
    let fast = builder.create_block();
    let slow = builder.create_block();
    let joined = builder.create_block();
    builder.ins().brif(block, fast, &[], slow, &[]);

    builder.switch_to_block(fast);
    let pointer = regs.value(builder, src);
    let matches = emit_block_variant_match(builder, pointer, id, variant);
    let matches = builder.ins().uextend(types::I64, matches);
    store_scalar_result(builder, context, pc, dst, matches, ScalarType::Bool);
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

pub(super) fn emit_is_block(builder: &mut FunctionBuilder<'_>, tag: Value) -> Value {
    let owned = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
    let borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_BORROWED);
    builder.ins().bor(owned, borrowed)
}

fn emit_block_variant_match(
    builder: &mut FunctionBuilder<'_>,
    block: Value,
    id: EnumId,
    variant: u32,
) -> Value {
    let kind = builder
        .ins()
        .load(types::I8, MemFlagsData::trusted(), block, BLOCK_KIND);
    let is_enum = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, kind, i64::from(BLOCK_ENUM));
    let block_id = builder
        .ins()
        .load(types::I32, MemFlagsData::trusted(), block, BLOCK_ID);
    let block_variant =
        builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), block, BLOCK_VARIANT);
    let same_id = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, block_id, i64::from(id.0));
    let same_variant = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, block_variant, i64::from(variant));
    let same = builder.ins().band(same_id, same_variant);
    builder.ins().band(is_enum, same)
}
