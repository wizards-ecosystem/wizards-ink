use super::*;

pub(super) fn emit_call_request(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    target: BodyId,
) {
    let EmitContext {
        state, regs, exit, ..
    } = context;
    let pointer = builder.func.dfg.value_type(state);
    for offset in 0..count {
        let source = start + offset;
        let valid = match context.direct_parameter_kinds[target.0 as usize][offset as usize] {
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
    if direct_static_tree_body(
        target,
        context.direct_parameter_kinds,
        context.guarded_returns,
    ) {
        let view = builder
            .ins()
            .load(pointer, IMMUTABLE_MEMORY, state, STATE_TREE_VIEW);
        let enabled = builder
            .ins()
            .load(types::I64, IMMUTABLE_MEMORY, view, TREE_ENABLED);
        let disabled = builder.ins().icmp_imm_s(IntCC::Equal, enabled, 0);
        fallback_if(builder, regs, disabled, exit, pc);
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
        let (value, tag) = match summary.result {
            DirectConstant::Scalar(value) => (value.bits(), value.kind().tag()),
            DirectConstant::EmptyTree(schema) => (
                TreeAggregate::encode_handle(u32::MAX, schema),
                SLOT_TREE_OBJECT,
            ),
        };
        emit_request(
            builder,
            context,
            NativeRequest {
                pc,
                dst,
                start,
                count,
                target,
                summary: Some((value, tag)),
            },
        );
        builder.switch_to_block(next_summary);
    }
    emit_request(
        builder,
        context,
        NativeRequest {
            pc,
            dst,
            start,
            count,
            target,
            summary: None,
        },
    );
}

struct NativeRequest {
    pc: usize,
    dst: Reg,
    start: Reg,
    count: u32,
    target: BodyId,
    summary: Option<(i64, i64)>,
}

fn emit_request(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    request: NativeRequest,
) {
    let NativeRequest {
        pc,
        dst,
        start,
        count,
        target,
        summary,
    } = request;
    let EmitContext { regs, exit, .. } = context;
    let mut live = context.spill_at[pc].clone();
    if let Some(continuation) = context.spill_at.get(pc + 1) {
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
