mod arithmetic;
mod blocks;
mod collections;
mod constructs;
mod control;
mod places;

pub(super) use arithmetic::{native_number, native_numeric};
pub(super) use blocks::{direct_scalar_kind_at, emit_block_release, emit_direct_predicate};
pub(super) use collections::emit_int_list_guard;

use std::collections::HashMap;

use cranelift::codegen::ir::{FuncRef, MemFlagsData};
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::SlotTag;
use crate::aggregates::Shape;
use crate::eligibility::{cleanup_needs_runtime, scalar_closure_plan, schedule_op};
use wizexec::native::{STATUS_RETIRE, STATUS_SCHEDULE, STATUS_SPAWN};
use wizir::code::Program;
use wizir::code::{Body, Mode as OperandMode, Op, Reg, local_operand};

use super::compile::NativeHelperRefs;
use super::eligibility::DirectParameterKind;
use super::fusion::FusedStruct;
use super::guarded_returns::DirectGuardedReturn;
use super::registers::{NativeRegisters, native_regs};
use super::sign::{RangeGuards, SignFacts};
use super::{
    EXIT_COUNT, EXIT_DST, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TARGET, EXIT_TRAP,
    HELPER_DELIVERY, HELPER_RAISED, HELPER_SUCCESS, NativeTrapKind, STATUS_CLEANUP,
    STATUS_FINISHED, STATUS_SYNTHETIC, STATUS_VM_FALLBACK, ScalarType, TRAP_RAISED,
};
use arithmetic::emit_arithmetic_op;
use blocks::{emit_block_construct, emit_is_variant, emit_release_held};
use collections::{emit_cleanup, emit_release_register};
use constructs::{emit_call_op, emit_variant_construct};
use control::{
    emit_back_edge, emit_condition_branch, emit_direct_return, emit_finish_return, emit_increment,
    emit_int_limit_branch, emit_spawn,
};
use places::emit_place_op;

#[derive(Clone, Copy)]
pub(super) struct EmitContext<'regs> {
    pub(super) state: Value,
    pub(super) regs: &'regs NativeRegisters,
    pub(super) exit: Value,
    pub(super) helpers: NativeHelperRefs,
    pub(super) body: &'regs Body,
    pub(super) guarded_lists: &'regs [Option<Reg>],
    pub(super) guarded_borrows: &'regs [bool],
    pub(super) aliasable: &'regs [bool],
    pub(super) sign: &'regs SignFacts,
    pub(super) guards: &'regs RangeGuards,
    pub(super) program: &'regs Program,
    pub(super) field_paths: &'regs HashMap<u32, (cranelift::codegen::ir::GlobalValue, u32)>,
    pub(super) direct_parameter_kinds: &'regs [Vec<DirectParameterKind>],
    pub(super) block_results: &'regs [bool],
    pub(super) guarded_returns: &'regs [Vec<DirectGuardedReturn>],
    pub(super) owners: &'regs [Vec<bool>],
    pub(super) kinds: &'regs [Option<ScalarType>],
    pub(super) fused_structs: &'regs [Option<FusedStruct>],
    pub(super) fused_list_reads: &'regs [bool],
    pub(super) direct_functions: &'regs [Option<FuncRef>],
    /// In a direct call entry, the calls it may still admit inline.
    pub(super) allowance: Option<Value>,
    pub(super) machine_stride: usize,
    pub(super) direct: bool,
    pub(super) standalone: bool,
    pub(super) loans: bool,
    pub(super) channel_retirements: bool,
}

/// Every way into a loop except its back edges meets in the preheader, so the header carries only what the loop changes.
#[derive(Clone, Copy)]
pub(super) struct Targets<'blocks> {
    pub(super) blocks: &'blocks [Block],
    pub(super) preheaders: &'blocks [Option<Block>],
    pub(super) guarded: &'blocks [Option<Block>],
    pub(super) regions: &'blocks [usize],
}

impl Targets<'_> {
    fn get(&self, from: usize, to: usize) -> Option<Block> {
        let block = *self.blocks.get(to)?;
        Some(match self.guarded[to] {
            Some(entry) if self.regions[from] != self.regions[to] => entry,
            _ if to > from => self.preheaders[to].unwrap_or(block),
            _ => block,
        })
    }

    fn continue_at(
        &self,
        builder: &mut FunctionBuilder<'_>,
        pc: usize,
        at: usize,
    ) -> Result<(), String> {
        let block = self
            .get(pc, at)
            .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
        if block != self.blocks[pc] {
            builder.ins().jump(block, &[]);
        }
        Ok(())
    }

    fn next(&self, builder: &mut FunctionBuilder<'_>, pc: usize) -> Result<(), String> {
        self.continue_at(builder, pc, pc + 1)
    }

    fn branch(&self, from: usize, target: u32) -> Result<Block, String> {
        self.get(from, target as usize)
            .ok_or_else(|| format!("branch target {target} is outside its body"))
    }
}

pub(super) fn emit_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let regs = context.regs;
    if context.channel_retirements {
        let check = builder.ins().call(context.helpers.retirements_pending, &[]);
        let pending = builder.inst_results(check)[0];
        // The hosted tier exports the active continuation to the VM at this
        // same pc. Standalone execution drains the queue in its own scheduler.
        let status = if context.standalone {
            STATUS_RETIRE
        } else {
            STATUS_VM_FALLBACK
        };
        exit_if(builder, regs, pending, context.exit, pc, status);
        if let Op::Store(wizir::code::local_place!(reg), _) = op
            && let Some(shadow) = context.body.shadow_of(reg)
        {
            emit_release_register(builder, context, pc, shadow);
        }
    }
    if context.standalone {
        let handoff = if let Op::Spawn(dst, src) = op {
            Some((STATUS_SPAWN, 0, dst, src, 0))
        } else {
            schedule_op(op, context.program)
                .map(|(op, dst, src, count)| (STATUS_SCHEDULE, op as u32, dst, src, count))
        };
        if let Some((status, target, dst, src, count)) = handoff {
            for (offset, value) in [
                (EXIT_DST, dst),
                (EXIT_START, src),
                (EXIT_TARGET, target),
                (EXIT_COUNT, count),
            ] {
                let value = builder.ins().iconst(types::I32, i64::from(value));
                store_exit(builder, context.exit, offset, value);
            }
            emit_vm_exit(builder, regs, context.exit, pc, status);
            return Ok(());
        }
    }
    match op {
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::CheckPlace(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..) => emit_place_op(builder, op, pc, targets, context),
        Op::Call(..) => emit_call_op(builder, op, pc, targets, context),
        Op::Cleanup(_, plan)
            if cleanup_needs_runtime(context.body, context.program, plan)
                || (context.standalone && context.channel_retirements) =>
        {
            emit_vm_exit(builder, regs, context.exit, pc, STATUS_CLEANUP);
            Ok(())
        }
        Op::MapLit(_, _, _, true) => {
            emit_vm_exit(builder, regs, context.exit, pc, STATUS_CLEANUP);
            Ok(())
        }
        Op::ConstRef(..) | Op::CallDefault(..) => {
            if regs.direct_entry {
                let always = builder.ins().iconst(types::I8, 1);
                regs.handoff_if(builder, always, context.exit, pc);
                return targets.next(builder, pc);
            }
            emit_vm_exit(builder, regs, context.exit, pc, STATUS_SYNTHETIC);
            Ok(())
        }
        Op::Jump(target) => {
            builder.ins().jump(targets.branch(pc, target)?, &[]);
            Ok(())
        }
        Op::BackEdge(target) => emit_back_edge(builder, pc, targets, context, target),
        Op::JumpIfFalse(reg, target) => {
            emit_condition_branch(builder, pc, targets, regs, reg, target, IntCC::Equal)
        }
        Op::JumpIfTrue(reg, target) => {
            emit_condition_branch(builder, pc, targets, regs, reg, target, IntCC::NotEqual)
        }
        Op::JumpIfIntGe(value, limit, target) => {
            emit_int_limit_branch(builder, pc, targets, regs, (value, limit), target)
        }
        Op::IncrementInt(reg, target) => emit_increment(builder, pc, targets, context, reg, target),
        Op::Return(reg) => {
            if regs.direct_entry {
                emit_direct_return(builder, context, pc, reg);
            } else {
                emit_finish_return(builder, context, pc, reg);
            }
            Ok(())
        }
        Op::Panic(src) => {
            emit_panic(builder, context, pc, src);
            Ok(())
        }
        Op::Unreachable => {
            exit_trapped(builder, context, pc, NativeTrapKind::Unreachable as u32);
            Ok(())
        }
        _ => {
            emit_value_op(builder, op, pc, context)?;
            targets.next(builder, pc)
        }
    }
}

pub(super) fn emit_vm_fallback(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
) {
    emit_vm_exit(builder, regs, exit, pc, STATUS_VM_FALLBACK);
}

pub(super) fn fallback_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
) {
    exit_if(builder, regs, condition, exit, pc, STATUS_VM_FALLBACK);
}

pub(super) fn store_exit(
    builder: &mut FunctionBuilder<'_>,
    exit: Value,
    offset: i32,
    value: Value,
) {
    builder
        .ins()
        .store(MemFlagsData::trusted(), value, exit, offset);
}

pub(super) fn tag_offset(reg: Reg) -> i32 {
    value_offset(reg) + size_of::<i64>() as i32
}

pub(super) fn value_offset(reg: Reg) -> i32 {
    i32::try_from(i64::from(reg) * size_of::<i64>() as i64 * 2)
        .expect("a body register offset fits i32")
}

fn emit_value_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        helpers, program, ..
    } = context;
    match op {
        Op::Int(dst, value) => store_constant(builder, context, pc, dst, value, ScalarType::Int),
        Op::Float(dst, value) => {
            store_constant(
                builder,
                context,
                pc,
                dst,
                value.to_bits() as i64,
                ScalarType::Float,
            );
        }
        Op::Bool(dst, value) => {
            store_constant(
                builder,
                context,
                pc,
                dst,
                i64::from(value),
                ScalarType::Bool,
            );
        }
        Op::Unit(dst) => store_constant(builder, context, pc, dst, 0, ScalarType::Unit),
        Op::Number(dst, index) => {
            if let Some(number) = native_number(program, index) {
                store_constant(builder, context, pc, dst, number.bits(), number.kind());
            } else {
                emit_state_helper_call(builder, context, pc, &[dst], helpers.numeric, &[pc as i64]);
            }
        }
        Op::Numeric(.., numeric) | Op::NumericUnary(.., numeric) if !native_numeric(numeric) => {
            emit_raising_helper_call(
                builder,
                context,
                pc,
                &native_regs(op, program),
                helpers.numeric,
                &[pc as i64],
            );
        }
        Op::Decompose(..) => emit_raising_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.decompose,
            &[pc as i64],
        ),
        Op::None(dst) => {
            emit_variant_construct(builder, context, pc, dst, (0, 0), (program.world.option, 1));
        }
        Op::Some(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst, src],
                helpers.option_some,
                &[pc as i64],
            );
        }
        Op::VariantRef(dst, id, variant) if program.enum_variant_arity(id, variant) != Some(0) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst],
                helpers.function_ref,
                &[pc as i64],
            );
        }
        Op::VariantRef(dst, id, variant) => {
            if program.enum_variant_arity(id, variant) != Some(0) {
                return Err("native VariantRef requires a declared payload-free value".into());
            }
            emit_variant_construct(builder, context, pc, dst, (0, 0), (id, variant));
        }
        Op::Release(reg)
            if context.channel_retirements && context.body.shadow_of(reg).is_some() =>
        {
            let shadow = context.body.shadow_of(reg).expect("a shadowed release");
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[reg, shadow],
                helpers.shadow_release,
                &[i64::from(reg), i64::from(shadow)],
            );
        }
        Op::Release(reg) if context.body.cells.contains(&reg) => {}
        Op::Release(reg) => emit_release_register(builder, context, pc, reg),
        Op::Cleanup(scratch, plan) => emit_cleanup(builder, context, pc, scratch, plan),
        Op::List(dst, start, count) => emit_state_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.list_construct,
            &[i64::from(dst), i64::from(start), i64::from(count)],
        ),
        Op::Tuple(dst, start, count) => {
            emit_block_construct(builder, context, pc, dst, (start, count), Shape::Tuple);
        }
        Op::MapLit(dst, start, pairs, false) => emit_state_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.map_construct,
            &[i64::from(dst), i64::from(start), i64::from(pairs)],
        ),
        Op::Closure(dst, body, captures) => {
            let affected = native_regs(op, program);
            if scalar_closure_plan(context.body, context.kinds, pc, body, captures, program)
                .is_some()
            {
                emit_state_helper_call(
                    builder,
                    context,
                    pc,
                    &affected,
                    helpers.closure,
                    &[i64::from(dst), i64::from(body.0), i64::from(captures)],
                );
            } else {
                emit_state_helper_call(
                    builder,
                    context,
                    pc,
                    &affected,
                    helpers.capture_closure,
                    &[pc as i64],
                );
            }
        }
        Op::FnRef(dst, _) | Op::StructCtorRef(dst, _) | Op::BuiltinRef(dst, _) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst],
                helpers.function_ref,
                &[pc as i64],
            );
        }
        Op::Spawn(dst, src) => emit_spawn(builder, context, pc, dst, src),
        Op::IterLen(dst, src) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src],
            helpers.iter_len,
            &[i64::from(dst), i64::from(src)],
        ),
        Op::IterAdvance(dst, src) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src],
            helpers.iter_advance,
            &[i64::from(dst), i64::from(src)],
        ),
        Op::IterElem(dst, local_operand!(src, OperandMode::Copy), at) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src, at],
            helpers.iter_element,
            &[i64::from(dst), i64::from(src), i64::from(at)],
        ),
        Op::IterElem(..) => emit_raising_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.iter_take,
            &[pc as i64],
        ),
        Op::IsVariant(dst, src, id, variant) => {
            emit_is_variant(builder, context, pc, dst, src, id, variant);
        }
        Op::Str(dst, index) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst],
            helpers.text,
            &[i64::from(dst), i64::from(index)],
        ),
        Op::Concat(dst, start, count) => emit_state_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.concat,
            &[i64::from(dst), i64::from(start), i64::from(count)],
        ),
        Op::Format(dst, src, spec) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src],
            helpers.format,
            &[i64::from(dst), i64::from(src), i64::from(spec)],
        ),
        _ => return emit_arithmetic_op(builder, op, pc, context),
    }
    Ok(())
}

fn emit_vm_exit(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
    status: u32,
) {
    regs.spill_published(builder, pc);
    regs.spill_fuel(builder, exit);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, i64::from(status));
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
}

fn exit_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
    status: u32,
) {
    let fallback = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, fallback, &[], continued, &[]);
    builder.switch_to_block(fallback);
    emit_vm_exit(builder, regs, exit, pc, status);
    builder.switch_to_block(continued);
}

fn store_constant(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
    value: i64,
    kind: ScalarType,
) {
    let value = builder.ins().iconst(types::I64, value);
    store_scalar_result(builder, context, pc, reg, value, kind);
}

fn emit_state_helper_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    affected: &[Reg],
    helper: FuncRef,
    operands: &[i64],
) {
    let args = helper_args(builder, context.state, operands);
    emit_helper_call(
        builder,
        context.regs,
        affected,
        helper,
        &args,
        context.exit,
        pc,
    );
}

/// A helper that consumes its operands may raise a panic, which leaves through the trap exit with
/// the registers it left behind.
pub(super) fn emit_raising_helper_call(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    affected: &[Reg],
    helper: FuncRef,
    operands: &[i64],
) {
    let EmitContext {
        regs, exit, state, ..
    } = context;
    if regs.direct_entry {
        let always = builder.ins().iconst(types::I8, 1);
        regs.handoff_if(builder, always, exit, pc);
        return;
    }
    let args = helper_args(builder, state, operands);
    regs.spill(builder, affected.iter().copied());
    let call = builder.ins().call(helper, &args);
    let status = builder.inst_results(call)[0];
    regs.reload(builder, affected.iter().copied());
    if context.standalone && helper == context.helpers.builtin {
        let delivery = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, status, i64::from(HELPER_DELIVERY));
        exit_if(builder, regs, delivery, exit, pc, STATUS_CLEANUP);
    }
    let raised = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, status, i64::from(HELPER_RAISED));
    exit_trapped_if(builder, context, raised, pc, TRAP_RAISED);
    let failed = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, i64::from(HELPER_SUCCESS));
    fallback_if(builder, regs, failed, exit, pc);
}

/// A panic never continues: its helper raises it, and the VM runs it wherever the helper cannot.
fn emit_panic(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, pc: usize, src: Reg) {
    let operands = [i64::from(src), pc as i64];
    emit_raising_helper_call(
        builder,
        context,
        pc,
        &[src],
        context.helpers.panic,
        &operands,
    );
    emit_vm_fallback(builder, context.regs, context.exit, pc);
}

fn store_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    kind: ScalarType,
) {
    let tag = builder.ins().iconst(types::I64, kind.tag());
    regs.set(builder, reg, value, tag);
}

/// A scalar result may reuse a register that still owns a boxed value.
pub(super) fn store_scalar_result(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
    value: Value,
    kind: ScalarType,
) {
    if context.owners[pc][reg as usize] {
        emit_release_held(builder, context, pc, reg);
    }
    store_reg(builder, context.regs, reg, value, kind);
}

fn helper_args(builder: &mut FunctionBuilder<'_>, state: Value, operands: &[i64]) -> Vec<Value> {
    let mut args = vec![state];
    args.extend(
        operands
            .iter()
            .map(|operand| builder.ins().iconst(types::I32, *operand)),
    );
    args
}

/// A direct call's frame lives in its machine window, so there it hands itself to the resumable entry instead.
fn emit_helper_call(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    affected: &[Reg],
    helper: FuncRef,
    args: &[Value],
    exit: Value,
    pc: usize,
) {
    if regs.direct_entry {
        let always = builder.ins().iconst(types::I8, 1);
        regs.handoff_if(builder, always, exit, pc);
        return;
    }
    emit_register_helper_call(builder, regs, affected, helper, args, exit, pc);
}

fn emit_register_helper_call(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    affected: &[Reg],
    helper: FuncRef,
    args: &[Value],
    exit: Value,
    pc: usize,
) {
    regs.spill(builder, affected.iter().copied());
    let call = builder.ins().call(helper, args);
    let status = builder.inst_results(call)[0];
    let failed = builder
        .ins()
        .icmp_imm_s(IntCC::NotEqual, status, i64::from(HELPER_SUCCESS));
    fallback_if(builder, regs, failed, exit, pc);
    regs.reload(builder, affected.iter().copied());
}

fn lost_scalar_eligibility(pc: usize) -> String {
    format!("instruction {pc} lost scalar eligibility")
}

fn store_condition(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
    value: Value,
) {
    let value = builder.ins().uextend(types::I64, value);
    store_scalar_result(builder, context, pc, reg, value, ScalarType::Bool);
}

/// Terminal traps publish owners and operands of their active cleanup plan.
fn trap_if(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    condition: Value,
    pc: usize,
    kind: NativeTrapKind,
) {
    exit_trapped_if(builder, context, condition, pc, kind as u32);
}

fn exit_trapped_if(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    condition: Value,
    pc: usize,
    trap: u32,
) {
    let trapped = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, trapped, &[], continued, &[]);
    builder.switch_to_block(trapped);
    exit_trapped(builder, context, pc, trap);
    builder.switch_to_block(continued);
}

fn exit_trapped(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, pc: usize, trap: u32) {
    let EmitContext { regs, exit, .. } = context;
    regs.spill_live(builder, &regs.unwind[pc]);
    regs.spill_fuel(builder, exit);
    regs.store_trap_body(builder, exit);
    let trap = builder.ins().iconst(types::I32, i64::from(trap));
    store_exit(builder, exit, EXIT_TRAP, trap);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, i64::from(STATUS_FINISHED));
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
}

fn load_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    let bits = regs.value(builder, reg);
    builder.ins().bitcast(types::F64, MemFlagsData::new(), bits)
}

fn store_float(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    reg: Reg,
    value: Value,
) {
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    store_scalar_result(builder, context, pc, reg, bits, ScalarType::Float);
}
