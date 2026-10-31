use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::native::calls::{emit_owns_heap_value, emit_tag_in};
use crate::native::registers::NativeRegisters;
use crate::native::{
    EXIT_DST, EXIT_KIND, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TRAP, EXIT_VALUE, HELPER_SUCCESS,
    OWNED_TAGS, SLOT_TREE_OBJECT, STATUS_FINISHED, STATUS_SPAWN, STATUS_YIELDED, ScalarKind,
};
use crate::vm::code::Reg;

use super::arithmetic::{CheckedOp, emit_checked};
use super::trees::direct_scalar_kind_at;
use super::{EmitContext, Targets, load_reg, load_tag, store_exit, store_reg};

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
        emit_backedge(
            builder,
            regs,
            exit,
            target_block,
            target,
            &context.spill_at[target as usize],
        );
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
    let value = load_reg(builder, regs, reg);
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
    let value = load_reg(builder, regs, value);
    let limit = load_reg(builder, regs, limit);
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
    let value = load_reg(builder, regs, reg);
    let value = if context.guards.step_fits(pc, reg) {
        builder.ins().iadd_imm_s(value, 1)
    } else {
        let one = builder.ins().iconst(types::I64, 1);
        emit_checked(builder, context, pc, CheckedOp::Add, value, one)
    };
    store_reg(builder, regs, reg, value, ScalarKind::Int);
    emit_backedge(
        builder,
        regs,
        exit,
        targets.branch(pc, target)?,
        target,
        &context.spill_at[target as usize],
    );
    Ok(())
}

pub(super) fn emit_finish_return(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext { regs, exit, .. } = context;
    let value = load_reg(builder, regs, reg);

    regs.spill_return(builder, &context.spill_at[pc], context.body.param_count());
    regs.spill_fuel(builder, exit);
    store_exit(builder, exit, EXIT_VALUE, value);
    let zero = builder.ins().iconst(types::I32, 0);
    store_exit(builder, exit, EXIT_TRAP, zero);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let kind = load_tag(builder, regs, reg);
    let kind = builder.ins().ireduce(types::I32, kind);
    store_exit(builder, exit, EXIT_KIND, kind);
    let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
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
        builder.ins().iconst(types::I32, dst as i64),
        builder.ins().iconst(types::I32, src as i64),
        builder.ins().iconst(types::I32, pc as i64),
    ];
    let call = builder.ins().call(helpers.spawn, &args);
    let status = builder.inst_results(call)[0];
    let refused = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, HELPER_SUCCESS as i64);
    let handed = builder.create_block();
    let started = builder.create_block();
    builder.set_cold_block(handed);
    builder.ins().brif(refused, handed, &[], started, &[]);

    builder.switch_to_block(handed);
    regs.spill_live(builder, &context.spill_at[pc]);
    regs.spill_fuel(builder, exit);
    for (offset, value) in [
        (EXIT_PC, pc as i64),
        (EXIT_DST, dst as i64),
        (EXIT_START, src as i64),
        (EXIT_STATUS, STATUS_SPAWN as i64),
    ] {
        let value = builder.ins().iconst(types::I32, value);
        store_exit(builder, exit, offset, value);
    }
    regs.return_control(builder);

    builder.switch_to_block(started);
    regs.reload(builder, [dst, src]);
}

fn emit_backedge(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    target: Block,
    target_pc: u32,
    live: &[bool],
) {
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
    let pc = builder.ins().iconst(types::I32, target_pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_YIELDED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);

    builder.switch_to_block(continued);
    builder.ins().jump(target, &[]);
}

/// A direct call's return: the result in machine registers when the frame
/// owns nothing else and the result is one its caller can hold, and the
/// trampoline's return from the resumable entry otherwise.
pub(super) fn emit_direct_return(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
) {
    let EmitContext {
        regs, exit, body, ..
    } = context;
    let value = load_reg(builder, regs, reg);
    let tag = load_tag(builder, regs, reg);
    let deliverable = match (
        body.result_scalar,
        context.tree_results[regs.body_id.0 as usize],
    ) {
        (Some(kind), _) => {
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tag, ScalarKind::from(kind).tag())
        }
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
        let tag = load_tag(builder, regs, other);
        let owns = emit_owns_heap_value(builder, tag);
        regs.handoff_if(builder, owns, exit, pc);
    }
    regs.return_value(builder, value, tag);
}
