use cranelift::codegen::ir::{BlockArg, MemFlagsData};
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::SlotTag;
use wizexec::native::{LocalWriteback, SLOT_PLACE_BORROWED};
use wizir::code::{BodyId, Reg};

use super::eligibility::DirectParameterKind;
use super::emit::{
    EmitContext, direct_scalar_kind_at, emit_block_release, emit_direct_predicate, fallback_if,
    store_exit,
};
use super::guarded_returns::{DirectConstant, DirectGuardedReturn};
use super::registers::NativeRegisters;
use super::state::{STATE_CALL_ALLOWANCE, STATE_MACHINE_BASE, STATE_STACK_FLOOR};
use super::{
    CLEARED_TAGS, EXIT_COUNT, EXIT_DST, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TAG, EXIT_TARGET,
    EXIT_VALUE, OWNED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_OPAQUE, SLOT_UNINIT,
    STATUS_CALL, STATUS_VALUE_CALL,
};

#[derive(Clone, Copy)]
pub(super) struct NativeCall<'writebacks> {
    pub(super) pc: usize,
    pub(super) dst: Reg,
    pub(super) start: Reg,
    pub(super) count: u32,
    pub(super) target: BodyId,
    pub(super) writebacks: &'writebacks [LocalWriteback],
}

/// A machine call when the callee is direct and allowance, stack, fuel and destination permit;
/// otherwise the trampoline, which enters the callee's resumable entry at its start.
pub(super) fn emit_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    continuation: Block,
) {
    let NativeCall {
        dst,
        start,
        count,
        target,
        ..
    } = call;
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let kinds = &context.direct_parameter_kinds[target.0 as usize];
    emit_argument_checks(builder, context, call);
    if !call.writebacks.is_empty() {
        emit_request(builder, context, call, None);
        return;
    }
    let Some(callee) = context.direct_functions[target.0 as usize] else {
        emit_request(builder, context, call, None);
        return;
    };

    let allowance = context.allowance.unwrap_or_else(|| {
        builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            state,
            STATE_CALL_ALLOWANCE,
        )
    });
    let fuel = regs.fuel(builder);
    let mut direct = emit_machine_call_permitted(builder, context, allowance, fuel, dst);
    if context.standalone && !regs.direct_entry {
        for (offset, kind) in kinds.iter().enumerate() {
            if matches!(kind, DirectParameterKind::Scalar(_)) {
                continue;
            }
            let tag = regs.tag(builder, start + offset as Reg);
            let no_place = builder
                .ins()
                .icmp_imm_s(IntCC::NotEqual, tag, SLOT_PLACE_BORROWED);
            direct = builder.ins().band(direct, no_place);
        }
    }
    let machine = builder.create_block();
    let trampoline = builder.create_block();
    builder.ins().brif(direct, machine, &[], trampoline, &[]);

    builder.switch_to_block(trampoline);
    emit_trampoline_call(builder, context, call);

    builder.switch_to_block(machine);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    emit_guarded_returns(builder, context, call, continuation, remaining);

    let window = emit_callee_window(builder, context);
    let allowance = builder.ins().iadd_imm_s(allowance, -1);
    let mut arguments = vec![state, remaining, allowance];
    for (offset, kind) in kinds.iter().enumerate() {
        let source = start + offset as Reg;
        arguments.push(regs.value(builder, source));
        if !matches!(kind, DirectParameterKind::Scalar(_)) {
            arguments.push(regs.raw_tag(builder, source));
        }
    }
    arguments.extend([window, exit]);
    for reg in start..start + count {
        regs.clear(builder, reg);
    }
    let inst = builder.ins().call(callee, &arguments);
    let &[value, metadata] = builder.inst_results(inst) else {
        unreachable!("a direct call entry returns a value and its metadata")
    };
    let tag = builder.ins().band_imm_u(metadata, i64::from(u32::MAX));
    let left = builder.ins().ushr_imm_u(metadata, 32);
    let left = builder.ins().ireduce(types::I32, left);
    let stopped = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let returned = builder.create_block();
    let staged = builder.create_block();
    builder.set_cold_block(staged);
    builder.ins().brif(stopped, staged, &[], returned, &[]);

    builder.switch_to_block(staged);
    emit_staged_call(builder, context, call, window);

    builder.switch_to_block(returned);
    let tag = match (
        context
            .program
            .types
            .rep(context.program.body(target).result)
            .scalar(),
        context.block_results[target.0 as usize],
    ) {
        (Some(kind), _) => builder.ins().iconst(types::I64, kind.tag()),
        (None, true) => builder.ins().iconst(types::I64, SLOT_BLOCK_OBJECT),
        (None, false) => tag,
    };
    regs.set(builder, dst, value, tag);
    regs.set_fuel(builder, left);
    builder.ins().jump(continuation, &[]);
}

pub(super) fn emit_owns_heap_value(builder: &mut FunctionBuilder<'_>, tag: Value) -> Value {
    emit_tag_in(builder, tag, &OWNED_TAGS)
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

fn emit_argument_checks(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
) {
    let NativeCall {
        pc,
        start,
        count,
        target,
        ..
    } = call;
    let EmitContext { regs, exit, .. } = context;
    let kinds = &context.direct_parameter_kinds[target.0 as usize];
    for (offset, kind) in kinds.iter().copied().enumerate().take(count as usize) {
        let source = if let Some(entry) = call
            .writebacks
            .iter()
            .find(|entry| entry.param == offset as Reg)
        {
            let Some(root) = entry.whole_register() else {
                continue;
            };
            root
        } else {
            start + offset as Reg
        };
        let valid = match kind {
            DirectParameterKind::Scalar(kind)
                if direct_scalar_kind_at(context, pc, source) != Some(kind) =>
            {
                let tag = regs.tag(builder, source);
                builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag())
            }
            DirectParameterKind::Block => {
                let tag = regs.tag(builder, source);
                let owned = builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
                let borrowed = builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_BORROWED);
                let block = builder.ins().bor(owned, borrowed);
                if context.standalone && !regs.direct_entry {
                    let place = builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tag, SLOT_PLACE_BORROWED);
                    builder.ins().bor(block, place)
                } else {
                    block
                }
            }
            DirectParameterKind::Tagged => {
                let tag = regs.tag(builder, source);
                let supported = builder.ins().icmp_imm_s(IntCC::NotEqual, tag, SLOT_OPAQUE);
                let initialized = builder.ins().icmp_imm_s(IntCC::NotEqual, tag, SLOT_UNINIT);
                builder.ins().band(supported, initialized)
            }
            DirectParameterKind::Scalar(_) => continue,
        };
        let invalid = builder.ins().icmp_imm_s(IntCC::Equal, valid, 0);
        fallback_if(builder, regs, invalid, exit, pc);
    }
}

fn emit_machine_call_permitted(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    allowance: Value,
    fuel: Value,
    dst: Reg,
) -> Value {
    let EmitContext { state, regs, .. } = context;
    let pointer = builder.func.dfg.value_type(state);
    let admitted = builder
        .ins()
        .icmp_imm_u(IntCC::UnsignedGreaterThan, allowance, 0);
    let fueled = builder
        .ins()
        .icmp_imm_u(IntCC::UnsignedGreaterThan, fuel, 1);
    let dst_tag = regs.tag(builder, dst);
    let dst_owns = emit_owns_heap_value(builder, dst_tag);
    let dst_free = builder.ins().icmp_imm_s(IntCC::Equal, dst_owns, 0);
    let floor = builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), state, STATE_STACK_FLOOR);
    let stack = builder.ins().get_stack_pointer(pointer);
    let roomy = builder.ins().icmp(IntCC::UnsignedGreaterThan, stack, floor);
    let direct = builder.ins().band(admitted, fueled);
    let direct = builder.ins().band(direct, dst_free);
    builder.ins().band(direct, roomy)
}

fn emit_trampoline_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
) {
    for summary in &context.guarded_returns[call.target.0 as usize] {
        let next_summary = builder.create_block();
        emit_summary_conditions(builder, context, call, summary, next_summary);
        emit_request(builder, context, call, Some(summary_result(summary.result)));
        builder.switch_to_block(next_summary);
    }
    emit_request(builder, context, call, None);
}

fn emit_guarded_returns(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    continuation: Block,
    remaining: Value,
) {
    let NativeCall {
        dst,
        start,
        count,
        target,
        ..
    } = call;
    let regs = context.regs;
    let kinds = &context.direct_parameter_kinds[target.0 as usize];
    // A guarded constant return stands for the call only where releasing the arguments only clears them.
    let mut cleared = None;
    for (offset, kind) in kinds.iter().enumerate().take(count as usize) {
        if *kind != DirectParameterKind::Tagged {
            continue;
        }
        let tag = regs.tag(builder, start + offset as Reg);
        let clears = emit_tag_in(builder, tag, &CLEARED_TAGS);
        cleared = Some(match cleared {
            Some(all) => builder.ins().band(all, clears),
            None => clears,
        });
    }
    for summary in &context.guarded_returns[target.0 as usize] {
        let next_summary = builder.create_block();
        emit_summary_conditions(builder, context, call, summary, next_summary);
        let (value, tag) = summary_result(summary.result);
        if let Some(cleared) = cleared {
            let inline = builder.create_block();
            let request = builder.create_block();
            builder.ins().brif(cleared, inline, &[], request, &[]);
            builder.switch_to_block(request);
            emit_request(builder, context, call, Some((value, tag)));
            builder.switch_to_block(inline);
        }
        emit_block_argument_releases(builder, context, call, &summary.releases);
        for reg in start..start + count {
            regs.clear(builder, reg);
        }
        let value = builder.ins().iconst(types::I64, value);
        let tag = builder.ins().iconst(types::I64, tag);
        regs.set(builder, dst, value, tag);
        regs.set_fuel(builder, remaining);
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(next_summary);
    }
}

fn emit_callee_window(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>) -> Value {
    let EmitContext { state, regs, .. } = context;
    let pointer = builder.func.dfg.value_type(state);
    if regs.direct_entry {
        builder.ins().iadd_imm_s(
            regs.base,
            (context.machine_stride * size_of::<i64>()) as i64,
        )
    } else {
        builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), state, STATE_MACHINE_BASE)
    }
}

fn emit_staged_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    window: Value,
) {
    let NativeCall {
        pc,
        dst,
        start,
        count,
        target,
        ..
    } = call;
    let EmitContext { state, regs, .. } = context;
    let published = published_across_call(regs, pc);
    regs.spill_live(builder, &published);
    let arguments = [
        state,
        regs.base,
        builder.ins().iconst(types::I32, i64::from(regs.body_id.0)),
        builder
            .ins()
            .iconst(types::I32, i64::from(context.body.registers)),
        builder.ins().iconst(types::I32, pc as i64),
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(start)),
        builder.ins().iconst(types::I32, i64::from(count)),
        window,
        builder.ins().iconst(types::I32, i64::from(target.0)),
        builder.ins().iconst(
            types::I32,
            i64::from(context.program.body(target).registers),
        ),
        builder
            .ins()
            .iconst(types::I32, i64::from(!regs.direct_entry)),
    ];
    builder.ins().call(context.helpers.stage_call, &arguments);
    regs.return_control(builder);
}

fn emit_summary_conditions(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    summary: &DirectGuardedReturn,
    next_summary: Block,
) {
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
}

pub(super) fn emit_value_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    callee: Option<Reg>,
    start: Reg,
    count: u32,
) {
    let EmitContext { regs, exit, .. } = context;
    let mut live = published_across_call(regs, pc);
    if let Some(reg) = callee {
        live[reg as usize] = true;
    }
    live[start as usize..(start + count) as usize].fill(true);
    regs.spill_live(builder, &live);
    regs.spill_fuel(builder, exit);
    for (offset, value) in [
        (EXIT_PC, pc as i64),
        (EXIT_STATUS, i64::from(STATUS_VALUE_CALL)),
    ] {
        let value = builder.ins().iconst(types::I32, value);
        store_exit(builder, exit, offset, value);
    }
    regs.return_control(builder);
}

fn emit_request(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    summary: Option<(i64, i64)>,
) {
    let NativeCall {
        pc,
        dst,
        start,
        count,
        target,
        writebacks,
    } = call;
    let EmitContext { regs, exit, .. } = context;
    let (value, tag) = summary.unwrap_or((0, SLOT_UNINIT));
    let value = builder.ins().iconst(types::I64, value);
    let tag = builder.ins().iconst(types::I32, tag);
    let (request, fresh) = regs.call_exit(builder, pc);
    builder
        .ins()
        .jump(request, &[BlockArg::Value(value), BlockArg::Value(tag)]);
    if !fresh {
        return;
    }
    builder.switch_to_block(request);
    let &[value, tag] = builder.block_params(request) else {
        unreachable!("a call request takes a value and a tag")
    };
    let mut live = published_across_call(regs, pc);
    live[start as usize..(start + count) as usize].fill(true);
    for entry in writebacks {
        for reg in entry
            .register()
            .into_iter()
            .chain(entry.selectors(context.program))
        {
            live[reg as usize] = true;
        }
    }
    regs.spill_live(builder, &live);
    regs.spill_fuel(builder, exit);
    store_exit(builder, exit, EXIT_VALUE, value);
    store_exit(builder, exit, EXIT_TAG, tag);
    for (offset, value) in [
        (EXIT_PC, pc as i64),
        (EXIT_DST, i64::from(dst)),
        (EXIT_START, i64::from(start)),
        (EXIT_COUNT, i64::from(count)),
        (EXIT_TARGET, i64::from(target.0)),
        (EXIT_STATUS, i64::from(STATUS_CALL)),
    ] {
        let value = builder.ins().iconst(types::I32, value);
        store_exit(builder, exit, offset, value);
    }
    regs.return_control(builder);
}

fn summary_result(result: DirectConstant) -> (i64, i64) {
    match result {
        DirectConstant::Scalar(value) => (value.bits(), value.kind().tag()),
        DirectConstant::FieldlessBlock(id, variant) => (
            wizexec::interp::value::Block::fieldless_raw(
                wizexec::interp::value::BLOCK_ENUM,
                id.0,
                variant,
            ),
            SLOT_BLOCK_OBJECT,
        ),
    }
}

/// The block arguments a guarded constant return stands in for, released in the order the callee
/// frees them.
fn emit_block_argument_releases(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    call: NativeCall<'_>,
    releases: &[u32],
) {
    let regs = context.regs;
    let kinds = &context.direct_parameter_kinds[call.target.0 as usize];
    for &param in releases.iter().filter(|&&param| param < call.count) {
        if kinds.get(param as usize) != Some(&DirectParameterKind::Block) {
            continue;
        }
        let reg = call.start + param;
        let tag = regs.tag(builder, reg);
        let owned = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_BLOCK_OBJECT);
        let release = builder.create_block();
        let released = builder.create_block();
        builder.ins().brif(owned, release, &[], released, &[]);
        builder.switch_to_block(release);
        let block = regs.value(builder, reg);
        emit_block_release(builder, context, block);
        builder.ins().jump(released, &[]);
        builder.switch_to_block(released);
    }
}

fn published_across_call(regs: &NativeRegisters, pc: usize) -> Vec<bool> {
    let mut published = regs.published[pc].clone();
    if let Some(continuation) = regs.published.get(pc + 1) {
        for (published, continuation) in published.iter_mut().zip(continuation) {
            *published |= *continuation;
        }
    }
    published
}
