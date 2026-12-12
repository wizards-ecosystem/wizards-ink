use cranelift::prelude::FunctionBuilder;

use crate::aggregates::Shape;
use crate::calls::{NativeCall, emit_call, emit_value_call};
use crate::eligibility::inline_count_ones;
use crate::fusion::FusedStruct;
use crate::registers::{is_builtin, list_push_writeback, native_regs};
use wizexec::native::{builtin_writeback, local_call_writebacks};
use wizir::builtin::Builtin;
use wizir::code::{Callee, Op, Reg};
use wizir::ids::{EnumId, StructId};

use super::arithmetic::emit_count_ones;
use super::blocks::emit_block_construct;
use super::collections::emit_int_list_push;
use super::places::emit_scalar_shuffle;
use super::{
    EmitContext, Targets, emit_raising_helper_call, emit_state_helper_call, lost_scalar_eligibility,
};

#[derive(Clone, Copy)]
struct StructCall {
    dst: Reg,
    start: Reg,
    count: u32,
    id: StructId,
}

pub(super) fn emit_call_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        helpers, program, ..
    } = context;
    match op {
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, id) => {
            let body = &program
                .callee_body(callee)
                .ok_or_else(|| format!("instruction {pc} has an invalid function"))?;
            if context.regs.direct_entry && context.direct_functions[body.0 as usize].is_none() {
                return Err(format!("instruction {pc} lost its native target"));
            }
            if program.body(*body).param_count() != count {
                return Err(format!("instruction {pc} has an invalid argument run"));
            }
            let continuation = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
            let writebacks = if id == 0 {
                Vec::new()
            } else {
                local_call_writebacks(program, context.body, op)
                    .ok_or_else(|| format!("instruction {pc} lost local writeback eligibility"))?
            };
            emit_call(
                builder,
                context,
                NativeCall {
                    pc,
                    dst,
                    start,
                    count,
                    target: *body,
                    writebacks: &writebacks,
                },
                continuation,
            );
            return Ok(());
        }
        Op::Call(_, Callee::Value(callee) | Callee::Bound(callee, _), start, count, 0) => {
            emit_value_call(builder, context, pc, Some(callee), start, count);
            return Ok(());
        }
        // A component can synchronously reenter Wizzy through an import. Leave
        // the direct-call windows and settle the call depth before dispatching.
        Op::Call(_, Callee::Builtin(id), start, count, 0)
            if wizexec::interp::builtins::component_operation(
                program.world.builtins[id.0 as usize].row.kind,
            ) =>
        {
            emit_value_call(builder, context, pc, None, start, count);
            return Ok(());
        }
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            if !context.direct
                && let Some(fused) = context.fused_structs[pc]
            {
                emit_fused_struct(
                    builder,
                    context,
                    pc,
                    fused,
                    StructCall {
                        dst,
                        start,
                        count,
                        id,
                    },
                );
                return targets.continue_at(builder, pc, fused.next);
            }
            emit_struct_construct(builder, context, pc, dst, (start, count), id);
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            emit_variant_construct(builder, context, pc, dst, (start, count), (id, variant));
        }
        Op::Call(dst, Callee::Builtin(id), start, 2, writebacks)
            if is_builtin(program, id, Builtin::ListPush)
                && list_push_writeback(program, writebacks)
                    .is_some_and(|root| !context.body.cells.contains(&root)) =>
        {
            let writeback = list_push_writeback(program, writebacks)
                .ok_or_else(|| format!("instruction {pc} lost list-push eligibility"))?;
            let value = start
                .checked_add(1)
                .ok_or_else(|| format!("instruction {pc} has an invalid argument run"))?;
            emit_int_list_push(builder, context, pc, dst, writeback, value);
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0) if is_builtin(program, id, Builtin::MapNew) => {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst],
                helpers.map_new,
                &[i64::from(dst)],
            );
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::CountOnes)
                && inline_count_ones(context.kinds, dst, start) =>
        {
            emit_count_ones(builder, context, pc, dst, start);
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if is_builtin(program, id, Builtin::TaskJoin) =>
        {
            emit_state_helper_call(
                builder,
                context,
                pc,
                &[dst, start],
                helpers.task_join,
                &[i64::from(dst), i64::from(start)],
            );
        }
        Op::Call(dst, Callee::Builtin(id), start, count, writebacks)
            if writebacks == 0 || builtin_writeback(program, op).is_some() =>
        {
            emit_raising_helper_call(
                builder,
                context,
                pc,
                &native_regs(op, program),
                helpers.builtin,
                &[
                    i64::from(dst),
                    i64::from(id.0),
                    i64::from(start),
                    i64::from(count),
                    pc as i64,
                ],
            );
        }
        _ => return Err(lost_scalar_eligibility(pc)),
    }
    targets.next(builder, pc)
}

pub(super) fn emit_variant_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    (id, variant): (EnumId, u32),
) {
    emit_block_construct(
        builder,
        context,
        pc,
        dst,
        (start, count),
        Shape::Enum(id, variant),
    );
}

fn emit_fused_struct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    fused: FusedStruct,
    StructCall {
        dst,
        start,
        count,
        id,
    }: StructCall,
) {
    debug_assert_eq!(fused.construct, dst);
    debug_assert_eq!(fused.start, start);
    debug_assert_eq!(fused.count, count);
    debug_assert_eq!(fused.id, id);
    let affected: Vec<_> = [fused.project, fused.construct, fused.local]
        .into_iter()
        .chain(start..start + count)
        .collect();
    emit_state_helper_call(
        builder,
        context,
        pc,
        &affected,
        context.helpers.construct_project,
        &[
            i64::from(fused.project),
            i64::from(fused.construct),
            i64::from(fused.local),
            i64::from(start),
            i64::from(count),
            i64::from(fused.field),
        ],
    );
    if let Some(shuffle) = fused.shuffle {
        emit_scalar_shuffle(builder, context, shuffle);
    }
}

fn emit_struct_construct(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    (start, count): (Reg, u32),
    id: StructId,
) {
    emit_block_construct(builder, context, pc, dst, (start, count), Shape::Struct(id));
}
