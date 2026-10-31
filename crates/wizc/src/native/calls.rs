use cranelift::codegen::ir::MemFlagsData;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::vm::code::{BodyId, Reg};

use super::aggregates::TreeAggregate;
use super::eligibility::DirectParameterKind;
use super::emit::{
    EmitContext, clear_reg, direct_scalar_kind_at, direct_static_tree_body, emit_direct_predicate,
    fallback_if, load_reg, load_tag, store_exit, store_tagged,
};
use super::fusion::DirectConstant;
use super::state::{
    IMMUTABLE_MEMORY, STATE_CALL_ALLOWANCE, STATE_MACHINE_BASE, STATE_STACK_FLOOR, STATE_TREE_VIEW,
    TREE_ENABLED,
};
use super::{
    CLEARED_TAGS, EXIT_COUNT, EXIT_DST, EXIT_KIND, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TARGET,
    EXIT_VALUE, HEAP_OWNED_TAGS, SLOT_OPAQUE, SLOT_TREE_BORROWED, SLOT_TREE_OBJECT, SLOT_UNINIT,
    STATUS_CALL, ScalarKind,
};

/// A guest call to a direct body. It runs as a machine call with its
/// admission counted inline when the call fits the allowance and the stack
/// budget, leaves fuel after its entry and has a destination that owns
/// nothing; the trampoline takes every other call. A callee that leaves compiled code hands its frames
/// over on the way out, so the call continues exactly where it stopped.
pub(super) fn emit_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall,
    continuation: Block,
) {
    let NativeCall {
        pc,
        dst,
        start,
        count,
        target,
    } = call;
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let pointer = builder.func.dfg.value_type(state);
    let kinds = &context.direct_parameter_kinds[target.0 as usize];
    for (offset, kind) in kinds.iter().copied().enumerate().take(count as usize) {
        let source = start + offset as Reg;
        let valid = match kind {
            DirectParameterKind::Scalar(kind)
                if direct_scalar_kind_at(context, pc, source) != Some(kind) =>
            {
                let tag = load_tag(builder, regs, source);
                builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag())
            }
            DirectParameterKind::Tree => {
                let tag = load_tag(builder, regs, source);
                let owned = builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
                let borrowed = builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
                builder.ins().bor(owned, borrowed)
            }
            DirectParameterKind::Tagged => {
                let tag = load_tag(builder, regs, source);
                let supported = builder.ins().icmp_imm_s(IntCC::NotEqual, tag, SLOT_OPAQUE);
                let initialized = builder.ins().icmp_imm_s(IntCC::NotEqual, tag, SLOT_UNINIT);
                builder.ins().band(supported, initialized)
            }
            DirectParameterKind::Scalar(_) => continue,
        };
        let invalid = builder.ins().icmp_imm_s(IntCC::Equal, valid, 0);
        fallback_if(builder, regs, invalid, exit, pc);
    }
    // A static tree body's direct entry runs only where the arena is on.
    let arena_known = regs.direct_entry
        && direct_static_tree_body(
            regs.body_id,
            context.direct_parameter_kinds,
            context.guarded_returns,
        );
    if !arena_known
        && direct_static_tree_body(
            target,
            context.direct_parameter_kinds,
            context.guarded_returns,
        )
    {
        let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
        let enabled = builder
            .ins()
            .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
        let disabled = builder.ins().icmp_imm_s(IntCC::Equal, enabled, 0);
        fallback_if(builder, regs, disabled, exit, pc);
    }

    let allowance = context.allowance.unwrap_or_else(|| {
        builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            state,
            STATE_CALL_ALLOWANCE,
        )
    });
    let fuel = regs.fuel(builder);
    let admitted = builder
        .ins()
        .icmp_imm_u(IntCC::UnsignedGreaterThan, allowance, 0);
    let fueled = builder
        .ins()
        .icmp_imm_u(IntCC::UnsignedGreaterThan, fuel, 1);
    let dst_tag = load_tag(builder, regs, dst);
    let dst_owns = emit_owns_heap_value(builder, dst_tag);
    let dst_free = builder.ins().icmp_imm_s(IntCC::Equal, dst_owns, 0);
    let floor = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), state, STATE_STACK_FLOOR);
    let stack = builder.ins().get_stack_pointer(pointer);
    let roomy = builder.ins().icmp(IntCC::UnsignedGreaterThan, stack, floor);
    let direct = builder.ins().band(admitted, fueled);
    let direct = builder.ins().band(direct, dst_free);
    let direct = builder.ins().band(direct, roomy);
    let machine = builder.create_block();
    let trampoline = builder.create_block();
    builder.ins().brif(direct, machine, &[], trampoline, &[]);

    builder.switch_to_block(trampoline);
    emit_trampoline_call(builder, context, call);

    builder.switch_to_block(machine);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    // A guarded constant return stands for the call only where releasing the
    // arguments is clearing them; a tagged argument shows that by its tag.
    let mut cleared = None;
    for (offset, kind) in kinds.iter().enumerate().take(count as usize) {
        if *kind != DirectParameterKind::Tagged {
            continue;
        }
        let tag = load_tag(builder, regs, start + offset as Reg);
        let clears = emit_tag_in(builder, tag, &CLEARED_TAGS);
        cleared = Some(match cleared {
            Some(all) => builder.ins().band(all, clears),
            None => clears,
        });
    }
    for summary in &context.guarded_returns[target.0 as usize] {
        let next_summary = builder.create_block();
        for condition in &summary.conditions {
            let actual = emit_direct_predicate(builder, context, pc, start, condition.predicate);
            let matches = if condition.expected {
                actual
            } else {
                builder.ins().icmp_imm_s(IntCC::Equal, actual, 0)
            };
            let next_condition = builder.create_block();
            builder
                .ins()
                .brif(matches, next_condition, &[], next_summary, &[]);
            builder.switch_to_block(next_condition);
        }
        let (value, tag) = summary_result(summary.result);
        if let Some(cleared) = cleared {
            let inline = builder.create_block();
            let request = builder.create_block();
            builder.ins().brif(cleared, inline, &[], request, &[]);
            builder.switch_to_block(request);
            emit_request(builder, context, call, Some((value, tag)));
            builder.switch_to_block(inline);
        }
        for reg in start..start + count {
            clear_reg(builder, regs, reg);
        }
        let value = builder.ins().iconst(types::I64, value);
        let tag = builder.ins().iconst(types::I64, tag);
        store_tagged(builder, regs, dst, value, tag);
        regs.set_fuel(builder, remaining);
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(next_summary);
    }

    let window = if regs.direct_entry {
        builder.ins().iadd_imm_s(
            regs.base,
            (context.machine_stride * size_of::<i64>()) as i64,
        )
    } else {
        builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), state, STATE_MACHINE_BASE)
    };
    let allowance = builder.ins().iadd_imm_s(allowance, -1);
    let mut arguments = vec![state, remaining, allowance];
    for (offset, kind) in kinds.iter().enumerate() {
        let source = start + offset as Reg;
        arguments.push(load_reg(builder, regs, source));
        if *kind == DirectParameterKind::Tagged {
            arguments.push(load_tag(builder, regs, source));
        }
    }
    arguments.extend([window, exit]);
    for reg in start..start + count {
        clear_reg(builder, regs, reg);
    }
    let callee =
        context.direct_functions[target.0 as usize].expect("a direct body has a direct call entry");
    let inst = builder.ins().call(callee, &arguments);
    let &[value, metadata] = builder.inst_results(inst) else {
        unreachable!("a direct call entry returns a value and its metadata")
    };
    let tag = builder.ins().band_imm_u(metadata, u32::MAX as i64);
    let left = builder.ins().ushr_imm_u(metadata, 32);
    let left = builder.ins().ireduce(types::I32, left);
    let stopped = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let returned = builder.create_block();
    let staged = builder.create_block();
    builder.set_cold_block(staged);
    builder.ins().brif(stopped, staged, &[], returned, &[]);

    builder.switch_to_block(staged);
    let mut published = regs.published[pc].clone();
    if let Some(continuation) = regs.published.get(pc + 1) {
        for (published, continuation) in published.iter_mut().zip(continuation) {
            *published |= *continuation;
        }
    }
    regs.spill_live(builder, &published);
    let arguments = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, regs.body_id.0 as i64),
        builder
            .ins()
            .iconst(types::I32, context.body.registers as i64),
        builder.ins().iconst(types::I32, pc as i64),
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, start as i64),
        builder.ins().iconst(types::I32, count as i64),
        window,
        builder.ins().iconst(types::I32, target.0 as i64),
        builder
            .ins()
            .iconst(types::I32, context.program.body(target).registers as i64),
        builder
            .ins()
            .iconst(types::I32, i64::from(!regs.direct_entry)),
    ];
    builder.ins().call(context.helpers.stage_call, &arguments);
    regs.return_control(builder);

    builder.switch_to_block(returned);
    let tag = match (
        context.program.body(target).result_scalar,
        context.tree_results[target.0 as usize],
    ) {
        (Some(kind), _) => builder
            .ins()
            .iconst(types::I64, ScalarKind::from(kind).tag()),
        (None, true) => builder.ins().iconst(types::I64, SLOT_TREE_OBJECT),
        (None, false) => tag,
    };
    store_tagged(builder, regs, dst, value, tag);
    regs.set_fuel(builder, left);
    builder.ins().jump(continuation, &[]);
}

#[derive(Clone, Copy)]
pub(super) struct NativeCall {
    pub pc: usize,
    pub dst: Reg,
    pub start: Reg,
    pub count: u32,
    pub target: BodyId,
}

fn summary_result(result: DirectConstant) -> (i64, i64) {
    match result {
        DirectConstant::Scalar(value) => (value.bits(), value.kind().tag()),
        DirectConstant::EmptyTree(schema) => (
            TreeAggregate::encode_handle(u32::MAX, schema),
            SLOT_TREE_OBJECT,
        ),
    }
}

/// Whether `tag` is one of `tags`, all below 64.
pub(super) fn emit_tag_in(builder: &mut FunctionBuilder<'_>, tag: Value, tags: &[i64]) -> Value {
    let mask = tags.iter().fold(0_u64, |mask, tag| mask | 1 << tag);
    let in_range = builder.ins().icmp_imm_u(IntCC::UnsignedLessThan, tag, 64);
    let one = builder.ins().iconst(types::I64, 1);
    let bit = builder.ins().ishl(one, tag);
    let hit = builder.ins().band_imm_u(bit, mask as i64);
    let hit = builder.ins().icmp_imm_s(IntCC::NotEqual, hit, 0);
    builder.ins().band(in_range, hit)
}

/// Whether a tag names a value the state must release.
pub(super) fn emit_owns_heap_value(builder: &mut FunctionBuilder<'_>, tag: Value) -> Value {
    emit_tag_in(builder, tag, HEAP_OWNED_TAGS)
}

/// Hands the call to the trampoline, with the guarded summary that holds for
/// its arguments, if any.
fn emit_trampoline_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall,
) {
    for summary in &context.guarded_returns[call.target.0 as usize] {
        let next_summary = builder.create_block();
        for condition in &summary.conditions {
            let actual =
                emit_direct_predicate(builder, context, call.pc, call.start, condition.predicate);
            let matches = if condition.expected {
                actual
            } else {
                builder.ins().icmp_imm_s(IntCC::Equal, actual, 0)
            };
            let next_condition = builder.create_block();
            builder
                .ins()
                .brif(matches, next_condition, &[], next_summary, &[]);
            builder.switch_to_block(next_condition);
        }
        emit_request(builder, context, call, Some(summary_result(summary.result)));
        builder.switch_to_block(next_summary);
    }
    emit_request(builder, context, call, None);
}

fn emit_request(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall,
    summary: Option<(i64, i64)>,
) {
    let NativeCall {
        pc,
        dst,
        start,
        count,
        target,
    } = call;
    let EmitContext { regs, exit, .. } = context;
    let mut live = regs.published[pc].clone();
    if let Some(continuation) = regs.published.get(pc + 1) {
        for (live, continuation) in live.iter_mut().zip(continuation) {
            *live |= *continuation;
        }
    }
    live[start as usize..(start + count) as usize].fill(true);
    regs.spill_live(builder, &live);
    regs.spill_fuel(builder, exit);
    let (value, tag) = summary.unwrap_or((0, SLOT_UNINIT));
    let value = builder.ins().iconst(types::I64, value);
    store_exit(builder, exit, EXIT_VALUE, value);
    for (offset, value) in [
        (EXIT_PC, pc as i64),
        (EXIT_DST, dst as i64),
        (EXIT_START, start as i64),
        (EXIT_COUNT, count as i64),
        (EXIT_TARGET, target.0 as i64),
        (EXIT_KIND, tag),
        (EXIT_STATUS, STATUS_CALL as i64),
    ] {
        let value = builder.ins().iconst(types::I32, value);
        store_exit(builder, exit, offset, value);
    }
    regs.return_control(builder);
}
