mod arithmetic;
mod collections;
mod constructs;
mod control;
mod places;
mod trees;

pub(super) use arithmetic::{native_number, native_numeric};
pub(super) use collections::emit_int_list_guard;
pub(super) use trees::{direct_scalar_kind_at, direct_static_tree_body, emit_direct_predicate};

use std::collections::HashMap;

use cranelift::codegen::ir::{FuncRef, MemFlagsData};
use cranelift::prelude::{Block, FloatCC, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::vm::Program;
use crate::vm::code::{Body, Mode as OperandMode, Op, Operand, Place, Reg, Root};

use super::aggregates::TreeSchema;
use super::compile::NativeHelperRefs;
use super::eligibility::DirectParameterKind;
use super::fusion::{DirectGuardedReturn, FusedAggregatePair, FusedStruct, FusedTreeWrapper};
use super::registers::{NativeRegisters, native_regs};
use super::sign::{RangeGuards, SignFacts};
use super::{
    EXIT_PC, EXIT_STATUS, EXIT_TRAP, HELPER_SUCCESS, NativeTrapKind, STATUS_FINISHED,
    STATUS_VM_FALLBACK, ScalarKind,
};
use arithmetic::{
    CheckedOp, FloatOp, emit_checked_imm, emit_checked_int, emit_div, emit_div_imm, emit_equality,
    emit_float, emit_int_negate, emit_numeric, emit_ordering_op,
};
use collections::{emit_cleanup, emit_release_register};
use constructs::{emit_call_op, emit_fused_pair, emit_fused_tree_wrapper, emit_variant_construct};
use control::{
    emit_condition_branch, emit_direct_return, emit_finish_return, emit_increment,
    emit_int_limit_branch, emit_jump, emit_spawn,
};
use places::emit_place_op;
use trees::emit_is_variant;

#[derive(Clone, Copy)]
pub(super) struct EmitContext<'regs> {
    pub(super) state: Value,
    pub(super) regs: &'regs NativeRegisters,
    pub(super) exit: Value,
    pub(super) tree_fields: Option<Value>,
    pub(super) helpers: NativeHelperRefs,
    pub(super) body: &'regs Body,
    pub(super) guarded_lists: &'regs [Option<Reg>],
    pub(super) guarded_borrows: &'regs [bool],
    /// Registers that can hold the same compact object as another register: a
    /// parameter, a borrow, or the local a borrow names.
    pub(super) aliasable: &'regs [bool],
    pub(super) sign: &'regs SignFacts,
    pub(super) guards: &'regs RangeGuards,
    pub(super) program: &'regs Program,
    pub(super) field_paths: &'regs HashMap<u32, (cranelift::codegen::ir::GlobalValue, u32)>,
    pub(super) tree_schemas: &'regs [TreeSchema],
    pub(super) tree_schema_tags: &'regs [Vec<u8>],
    pub(super) direct_parameter_kinds: &'regs [Vec<DirectParameterKind>],
    pub(super) tree_results: &'regs [bool],
    pub(super) guarded_returns: &'regs [Vec<DirectGuardedReturn>],
    pub(super) kinds: &'regs [Option<ScalarKind>],
    pub(super) spill_at: &'regs [Vec<bool>],
    pub(super) fused_structs: &'regs [Option<FusedStruct>],
    pub(super) fused_pairs: &'regs [Option<FusedAggregatePair>],
    pub(super) fused_tree_wrappers: &'regs [Option<FusedTreeWrapper>],
    pub(super) fused_list_reads: &'regs [bool],
    /// Each direct body's direct call entry.
    pub(super) direct_functions: &'regs [Option<FuncRef>],
    /// In a direct call entry, the calls it may still admit inline.
    pub(super) allowance: Option<Value>,
    pub(super) machine_stride: usize,
    pub(super) entries: &'regs [bool],
    pub(super) direct: bool,
}

/// Where native control lands: a loop region's guarded entry when the edge
/// enters that region from outside it, a loop header's preheader when the edge
/// runs forward to it, and the target's own block otherwise. Every way into a
/// loop except its back edges meets in the preheader, so the header carries
/// only what the loop changes.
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
    if let Some(fused) = context.fused_tree_wrappers[pc] {
        return emit_fused_tree_wrapper(builder, pc, targets, context, fused);
    }
    if let Some(fused) = context.fused_pairs[pc] {
        emit_fused_pair(builder, context, pc, fused);
        return targets.continue_at(builder, pc, pc + 3);
    }
    match op {
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::CheckPlace(..)
        | Op::ReadPath(..)
        | Op::WritePath(..) => emit_place_op(builder, op, pc, targets, context),
        Op::Call(..) => emit_call_op(builder, op, pc, targets, context),
        Op::Jump(target) => emit_jump(builder, pc, targets, context, target),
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
        _ => {
            emit_value_op(builder, op, pc, context)?;
            targets.next(builder, pc)
        }
    }
}

fn emit_value_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        regs,
        helpers,
        program,
        ..
    } = context;
    match op {
        Op::Int(dst, value) => store_constant(builder, regs, dst, value, ScalarKind::Int),
        Op::Float(dst, value) => {
            store_constant(
                builder,
                regs,
                dst,
                value.to_bits() as i64,
                ScalarKind::Float,
            );
        }
        Op::Bool(dst, value) => {
            store_constant(builder, regs, dst, i64::from(value), ScalarKind::Bool);
        }
        Op::Unit(dst) => store_constant(builder, regs, dst, 0, ScalarKind::Unit),
        Op::Number(dst, index) => {
            let number = native_number(program, index)
                .ok_or_else(|| format!("native Number {index} is not a machine word"))?;
            store_constant(builder, regs, dst, number.bits(), number.kind());
        }
        Op::VariantRef(dst, id, variant) => {
            if program.enum_variant_arity(id, variant) != Some(0) {
                return Err("native VariantRef requires a declared payload-free value".into());
            }
            emit_variant_construct(builder, context, pc, dst, (0, 0), (id, variant));
        }
        Op::Release(reg) => emit_release_register(builder, context, pc, reg),
        Op::Cleanup(dst, plan) => emit_cleanup(builder, context, pc, dst, plan),
        Op::List(dst, _, 0) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst],
                helpers.list_new,
                &[dst as i64],
            );
        }
        Op::Closure(dst, body, captures) => emit_state_helper_call(
            builder,
            context,
            pc,
            &native_regs(op, program),
            helpers.closure,
            &[dst as i64, body.0 as i64, captures as i64],
        ),
        Op::Spawn(dst, src) => emit_spawn(builder, context, pc, dst, src),
        Op::IterLen(dst, src) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src],
            helpers.iter_len,
            &[dst as i64, src as i64],
        ),
        Op::IterElem(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
            at,
        ) => emit_state_helper_call(
            builder,
            context,
            pc,
            &[dst, src, at],
            helpers.iter_elem,
            &[dst as i64, src as i64, at as i64],
        ),
        Op::IsVariant(dst, src, id, variant) => {
            emit_is_variant(builder, context, pc, dst, src, id, variant);
        }
        Op::AddInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Add)
        }
        Op::SubInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Sub)
        }
        Op::MulInt(dst, a, b) => {
            emit_checked_int(builder, context, pc, dst, (a, b), CheckedOp::Mul)
        }
        Op::AddIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Add);
        }
        Op::SubIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Sub);
        }
        Op::MulIntImm(dst, src, immediate) => {
            emit_checked_imm(builder, context, pc, dst, (src, immediate), CheckedOp::Mul);
        }
        Op::DivInt(dst, a, b) => emit_div(builder, context, pc, dst, (a, b), false),
        Op::RemInt(dst, a, b) => emit_div(builder, context, pc, dst, (a, b), true),
        Op::DivIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), false);
        }
        Op::RemIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), true);
        }
        Op::NegInt(dst, src) => emit_int_negate(builder, context, pc, dst, src),
        Op::AddFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Add),
        Op::SubFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Sub),
        Op::MulFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Mul),
        Op::DivFloat(dst, a, b) => emit_float(builder, context, pc, dst, (a, b), FloatOp::Div),
        Op::NegFloat(dst, src) => {
            let value = load_float(builder, regs, src);
            let value = builder.ins().fneg(value);
            store_float(builder, regs, dst, value);
        }
        Op::Numeric(dst, a, b, numeric) => {
            emit_numeric(builder, context, pc, dst, (a, Some(b)), numeric);
        }
        Op::NumericUnary(dst, src, numeric) => {
            emit_numeric(builder, context, pc, dst, (src, None), numeric);
        }
        Op::Not(dst, src) => {
            let value = load_reg(builder, regs, src);
            let value = builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
            store_condition(builder, regs, dst, value);
        }
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let value = emit_equality(builder, context, pc, a, b, matches!(op, Op::Ne(..)));
            store_condition(builder, regs, dst, value);
        }
        Op::Lt(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedLessThan, FloatCC::LessThan),
        ),
        Op::Le(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
        ),
        Op::Gt(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
        ),
        Op::Ge(dst, a, b) => emit_ordering_op(
            builder,
            context,
            pc,
            dst,
            (a, b),
            (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
        ),
        _ => return Err(lost_scalar_eligibility(pc)),
    }
    Ok(())
}

fn lost_scalar_eligibility(pc: usize) -> String {
    format!("instruction {pc} lost scalar eligibility")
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

pub(super) fn load_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
) -> Value {
    regs.value(builder, reg)
}

pub(super) fn load_tag(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
) -> Value {
    regs.tag(builder, reg)
}

pub(super) fn store_tagged(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    tag: Value,
) {
    regs.set(builder, reg, value, tag);
}

pub(super) fn clear_reg(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) {
    regs.clear(builder, reg);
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

pub(super) fn initialized_offset(reg: Reg) -> i32 {
    register_offset(reg) + size_of::<i64>() as i32
}

pub(super) fn register_offset(reg: Reg) -> i32 {
    i32::try_from(reg as i64 * size_of::<i64>() as i64 * 2)
        .expect("a body register offset fits i32")
}

/// Calls a helper that works on the state's own register window. A direct
/// call's frame lives in its machine window, so there it hands itself to the
/// resumable entry before anything changes.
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

fn store_reg(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
    kind: ScalarKind,
) {
    let tag = builder.ins().iconst(types::I64, kind.tag());
    store_tagged(builder, regs, reg, value, tag);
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

/// Calls a helper whose arguments after the state are all `i32` operands.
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

fn store_constant(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: i64,
    kind: ScalarKind,
) {
    let value = builder.ins().iconst(types::I64, value);
    store_reg(builder, regs, reg, value, kind);
}

fn store_condition(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    reg: Reg,
    value: Value,
) {
    let value = builder.ins().uextend(types::I64, value);
    store_reg(builder, regs, reg, value, ScalarKind::Bool);
}

/// Terminal traps publish owners and operands of their active cleanup plan.
fn trap_if(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    condition: Value,
    pc: usize,
    kind: NativeTrapKind,
) {
    let EmitContext { regs, exit, .. } = context;
    let trapped = builder.create_block();
    let continued = builder.create_block();
    builder.ins().brif(condition, trapped, &[], continued, &[]);
    builder.switch_to_block(trapped);
    regs.spill_live(builder, &regs.unwind[pc]);
    regs.spill_fuel(builder, exit);
    regs.store_trap_body(builder, exit);
    let kind = builder.ins().iconst(types::I32, kind as i64);
    store_exit(builder, exit, EXIT_TRAP, kind);
    let pc = builder.ins().iconst(types::I32, pc as i64);
    store_exit(builder, exit, EXIT_PC, pc);
    let status = builder.ins().iconst(types::I32, STATUS_FINISHED as i64);
    store_exit(builder, exit, EXIT_STATUS, status);
    regs.return_control(builder);
    builder.switch_to_block(continued);
}

fn load_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg) -> Value {
    let bits = load_reg(builder, regs, reg);
    builder.ins().bitcast(types::F64, MemFlagsData::new(), bits)
}

fn store_float(builder: &mut FunctionBuilder<'_>, regs: &NativeRegisters, reg: Reg, value: Value) {
    let bits = builder
        .ins()
        .bitcast(types::I64, MemFlagsData::new(), value);
    store_reg(builder, regs, reg, bits, ScalarKind::Float);
}

/// Leaves compiled code for the VM to run `pc`, with `status` saying why.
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
    let status = builder.ins().iconst(types::I32, status as i64);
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
        .icmp_imm_s(IntCC::NotEqual, status, HELPER_SUCCESS as i64);
    fallback_if(builder, regs, failed, exit, pc);
    regs.reload(builder, affected.iter().copied());
}
