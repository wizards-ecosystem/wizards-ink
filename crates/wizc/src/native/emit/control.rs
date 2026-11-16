use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::native::calls::{emit_owns_heap_value, emit_tag_in};
use crate::native::registers::NativeRegisters;
use crate::native::{
    EXIT_DST, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TAG, EXIT_TRAP, EXIT_VALUE, HELPER_SUCCESS,
    OWNED_TAGS, SLOT_TREE_OBJECT, STATUS_FINISHED, STATUS_SPAWN, STATUS_YIELDED, ScalarType,
};
use crate::vm::code::Reg;

use super::arithmetic::{CheckedOp, emit_checked};
use super::trees::{direct_scalar_kind_at, emit_region_reset, reopen_region};
use super::{EmitContext, Targets, store_exit, store_reg};

pub(super) fn emit_jump(
    builder: &mut FunctionBuilder<'_>,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
    target: u32,
) -> Result<(), String> {
    let EmitContext { regs, exit, .. } = context;
    let target_block = targets.branch(pc, target)?;
    if target as usize <= pc {
        emit_backedge(builder, context, exit, target_block, target);
    } else {
        builder.ins().jump(target_block, &[]);
    }
    Ok(())
}

pub(super) fn emit_condition_branch(
    builder: &mut FunctionBuilder<'_>,
    pc: usize,
    targets: Targets<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    target: u32,
    condition: IntCC,
) -> Result<(), String> {
    let target = targets.branch(pc, target)?;
    let fallthrough = targets
        .get(pc, pc + 1)
        .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
    let value = regs.value(builder, reg);
    let taken = builder.ins().icmp_imm_s(condition, value, 0);
    builder.ins().brif(taken, target, &[], fallthrough, &[]);
    Ok(())
}

pub(super) fn emit_int_limit_branch(
    builder: &mut FunctionBuilder<'_>,
    pc: usize,
    targets: Targets<'_>,
    regs: &NativeRegisters,
    (value, limit): (Reg, Reg),
    target: u32,
) -> Result<(), String> {
    let value = regs.value(builder, value);
    let limit = regs.value(builder, limit);
    let taken = builder
        .ins()
        .icmp(IntCC::SignedGreaterThanOrEqual, value, limit);
    let fallthrough = targets
        .get(pc, pc + 1)
        .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
    builder
        .ins()
        .brif(taken, targets.branch(pc, target)?, &[], fallthrough, &[]);
    Ok(())
}

pub(super) fn emit_increment(
    builder: &mut FunctionBuilder<'_>,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
    reg: Reg,
    target: u32,
) -> Result<(), String> {
    let EmitContext { regs, exit, .. } = context;
    let value = regs.value(builder, reg);
    let value = if context.guards.step_fits(pc, reg) {
        builder.ins().iadd_imm_s(value, 1)
    } else {
        let one = builder.ins().iconst(types::I64, 1);
        emit_checked(builder, context, pc, CheckedOp::Add, value, one)
    };
    store_reg(builder, regs, reg, value, ScalarType::Int);
    emit_backedge(builder, context, exit, targets.branch(pc, target)?, target);
    Ok(())
}

pub(super) fn emit_finish_return(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext { regs, exit, .. } = context;
    let value = regs.value(builder, reg);

    regs.spill_return(
        builder,
        &context.regs.published[pc],
        context.body.param_count(),
    );
    regs.spill_fuel(builder, exit);
    store_exit(builder, exit, EXIT_VALUE, value);
    let zero = builder.ins().iconst(types::I32, 0);
    store_exit(builder, exit, EXIT_TRAP, zero);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let kind = regs.tag(builder, reg);
    let kind = builder.ins().ireduce(types::I32, kind);
    store_exit(builder, exit, EXIT_TAG, kind);
    let status = builder.ins().iconst(types::I32, i64::from(STATUS_FINISHED));
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
}

pub(super) fn emit_spawn(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
) {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        ..
    } = context;
    regs.spill(builder, [dst, src]);
    let args = [
        state,
        builder.ins().iconst(types::I32, i64::from(dst)),
        builder.ins().iconst(types::I32, i64::from(src)),
        builder.ins().iconst(types::I32, pc as i64),
    ];
    let call = builder.ins().call(helpers.spawn, &args);
    let status = builder.inst_results(call)[0];
    let refused = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, i64::from(HELPER_SUCCESS));
    let handed = builder.create_block();
    let started = builder.create_block();
    builder.set_cold_block(handed);
    builder.ins().brif(refused, handed, &[], started, &[]);

    builder.switch_to_block(handed);
    regs.spill_live(builder, &context.regs.published[pc]);
    regs.spill_fuel(builder, exit);
    for (offset, value) in [
        (EXIT_PC, pc as i64),
        (EXIT_DST, i64::from(dst)),
        (EXIT_START, i64::from(src)),
        (EXIT_STATUS, i64::from(STATUS_SPAWN)),
    ] {
        let value = builder.ins().iconst(types::I32, value);
        store_exit(builder, exit, offset, value);
    }
    regs.return_control(builder);

    builder.switch_to_block(started);
    regs.reload(builder, [dst, src]);
}

/// Machine registers when the frame owns nothing else and the caller can hold the result; otherwise the trampoline.
pub(super) fn emit_direct_return(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext {
        regs, exit, body, ..
    } = context;
    let value = regs.value(builder, reg);
    let tag = regs.tag(builder, reg);
    let deliverable = match (
        body.result_scalar,
        context.tree_results[regs.body_id.0 as usize],
    ) {
        (Some(kind), _) => builder.ins().icmp_imm_s(IntCC::Equal, tag, kind.tag()),
        (None, true) => builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT),
        (None, false) => emit_tag_in(builder, tag, &OWNED_TAGS),
    };
    let undeliverable = builder.ins().icmp_imm_s(IntCC::Equal, deliverable, 0);
    regs.handoff_if(builder, undeliverable, exit, pc);
    for other in 0..body.registers {
        if other == reg
            || !regs.published[pc][other as usize]
            || direct_scalar_kind_at(context, pc, other).is_some()
        {
            continue;
        }
        let tag = regs.tag(builder, other);
        let owns = emit_owns_heap_value(builder, tag);
        regs.handoff_if(builder, owns, exit, pc);
    }
    regs.return_value(builder, value, tag);
}

fn emit_backedge(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    exit: Value,
    target: Block,
    target_pc: u32,
) {
    let regs = context.regs;
    let live = &regs.published[target_pc as usize];
    if let Some(mark) = context.marks.loops[target_pc as usize] {
        emit_region_reset(builder, context, mark);
        reopen_region(builder, context.state, mark);
    }
    let fuel = regs.fuel(builder);
    let remaining = builder.ins().iadd_imm_s(fuel, -1);
    regs.set_fuel(builder, remaining);
    let exhausted = builder.ins().icmp_imm_s(IntCC::Equal, remaining, 0);
    let yielded = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(exhausted, yielded, &[], continued, &[]);

    builder.switch_to_block(yielded);
    regs.spill_live(builder, live);
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, i64::from(target_pc));
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, i64::from(STATUS_YIELDED));
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);

    builder.switch_to_block(continued);
    builder.ins().jump(target, &[]);
}
