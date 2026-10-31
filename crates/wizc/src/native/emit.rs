use std::collections::HashMap;

use cranelift::codegen::ir::{FuncRef, MemFlagsData};
use cranelift::prelude::{Block, FloatCC, FunctionBuilder, InstBuilder, IntCC, Value, types};

use crate::check::world::Builtin;
use crate::vm::Program;
use crate::vm::code::{Body, Callee, Mode as OperandMode, Op, Operand, Place, Proj, Reg, Root};

use super::aggregates::{PackedKind, PackedNode, TreeSchema};
use super::calls::{NativeCall, emit_call, emit_owns_heap_value, emit_tag_in};
use super::compile::NativeHelperRefs;
use super::eligibility::{
    DirectParameterKind, field_path, list_index, map_key, map_read_option, path_is_empty,
};
use super::fusion::{DirectGuardedReturn, FusedAggregatePair, FusedStruct, FusedTreeWrapper};
use super::registers::{NativeRegisters, list_push_writeback, native_regs};
use super::sign::{RangeGuards, SignFacts};
use super::state::{VIEW_CAPACITY, VIEW_DATA, VIEW_DIRTY, VIEW_LEN, VIEW_ROOT};
use super::{
    EXIT_DST, EXIT_KIND, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TRAP, EXIT_VALUE, HELPER_SUCCESS,
    NativeTrapKind, OWNED_TAGS, SLOT_BORROWED, SLOT_INT, SLOT_INT_LIST_BORROWED,
    SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_PACKED_OBJECT, SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT, SLOT_TREE_BORROWED, SLOT_TREE_OBJECT,
    SLOT_UNINIT, STATUS_FINISHED, STATUS_SPAWN, STATUS_VM_FALLBACK, STATUS_YIELDED, ScalarKind,
};

mod arithmetic;
mod collections;
mod trees;

use arithmetic::{
    FloatOp, emit_div, emit_div_imm, emit_equality, emit_float, emit_numeric, emit_ordering,
};
pub(super) use arithmetic::{native_number, native_numeric};
pub(super) use collections::emit_int_list_guard;
use collections::{
    borrow_reg, emit_clone_object, emit_int_list_check, emit_int_list_push, emit_int_list_read,
    emit_int_list_write, emit_int_map_write, emit_release_register, resize_integer,
};
pub(super) use trees::{direct_scalar_kind_at, direct_static_tree_body, emit_direct_predicate};
use trees::{
    emit_field_path_helper, emit_tree_construct, emit_tree_construct_schema,
    emit_tree_field_is_scalar, emit_tree_is_variant, emit_tree_project,
};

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

pub(super) fn emit_op(
    builder: &mut FunctionBuilder<'_>,
    op: Op,
    pc: usize,
    targets: Targets<'_>,
    context: EmitContext<'_>,
) -> Result<(), String> {
    let EmitContext {
        state,
        regs,
        exit,
        helpers,
        program,
        kinds,
        fused_structs,
        ..
    } = context;
    // A fused instruction continues after the last instruction it covers.
    let continue_at = |builder: &mut FunctionBuilder<'_>, at: usize| -> Result<(), String> {
        let block = targets
            .get(pc, at)
            .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
        if block != targets.blocks[pc] {
            builder.ins().jump(block, &[]);
        }
        Ok(())
    };
    let next = |builder: &mut FunctionBuilder<'_>| continue_at(builder, pc + 1);
    if let Some(fused) = context.fused_tree_wrappers[pc] {
        emit_tree_construct_schema(
            builder,
            context,
            pc,
            fused.final_dst,
            fused.start,
            fused.count,
            fused.schema,
        );
        clear_reg(builder, regs, fused.inner_dst);
        clear_reg(builder, regs, fused.intermediate);
        let continuation = targets
            .get(pc, pc + 3)
            .ok_or_else(|| format!("fused aggregate at {pc} falls off the end of its body"))?;
        builder.ins().jump(continuation, &[]);
        return Ok(());
    }
    if let Some(fused) = context.fused_pairs[pc] {
        let encode = |kind| match kind {
            PackedKind::Struct(id) => (0_i64, id.0 as i64, 0_i64),
            PackedKind::Enum(id, variant) => (1_i64, id.0 as i64, variant as i64),
        };
        let (first_tag, first_id, first_variant) = encode(fused.first);
        let (second_tag, second_id, second_variant) = encode(fused.second);
        let args = [
            state,
            builder.ins().iconst(types::I32, fused.final_dst as i64),
            builder.ins().iconst(types::I32, fused.source as i64),
            builder.ins().iconst(types::I32, fused.first_dst as i64),
            builder.ins().iconst(types::I32, fused.intermediate as i64),
            builder.ins().iconst(types::I32, first_tag),
            builder.ins().iconst(types::I32, first_id),
            builder.ins().iconst(types::I32, first_variant),
            builder.ins().iconst(types::I32, second_tag),
            builder.ins().iconst(types::I32, second_id),
            builder.ins().iconst(types::I32, second_variant),
        ];
        let affected = [
            fused.final_dst,
            fused.source,
            fused.first_dst,
            fused.intermediate,
        ];
        let slow = builder.create_block();
        let candidate = builder.create_block();
        let fast = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, fused.source);
        let packed = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_PACKED_OBJECT);
        builder.ins().brif(packed, candidate, &[], slow, &[]);

        builder.switch_to_block(candidate);
        let view = load_reg(builder, regs, fused.source);
        let pointer = builder.func.dfg.value_type(state);
        let view_pointer = resize_integer(builder, view, pointer);
        let len = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_LEN);
        let capacity = builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            view_pointer,
            VIEW_CAPACITY,
        );
        let root = builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), view_pointer, VIEW_ROOT);
        let next_len = builder.ins().iadd_imm_s(len, 2);
        let room = builder
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, next_len, capacity);
        let handle_room = builder.ins().icmp_imm_s(
            IntCC::UnsignedLessThanOrEqual,
            next_len,
            i64::from(u32::MAX),
        );
        let room = builder.ins().band(room, handle_room);
        let root_valid = builder.ins().icmp(IntCC::UnsignedLessThan, root, len);
        let room = builder.ins().band(room, root_valid);
        builder.ins().brif(room, fast, &[], slow, &[]);

        builder.switch_to_block(fast);
        let data = builder
            .ins()
            .load(pointer, MemFlagsData::trusted(), view_pointer, VIEW_DATA);
        let offset = resize_integer(builder, len, pointer);
        let offset = builder
            .ins()
            .imul_imm_s(offset, size_of::<PackedNode>() as i64);
        let first = builder.ins().iadd(data, offset);
        let second = builder
            .ins()
            .iadd_imm_s(first, size_of::<PackedNode>() as i64);
        let len32 = builder.ins().ireduce(types::I32, len);
        let first_child = builder.ins().ireduce(types::I32, root);
        for (node, tag, id, variant, child) in [
            (first, first_tag, first_id, first_variant, first_child),
            (second, second_tag, second_id, second_variant, len32),
        ] {
            for (offset, value) in [
                (0, builder.ins().iconst(types::I32, tag)),
                (4, builder.ins().iconst(types::I32, id)),
                (8, builder.ins().iconst(types::I32, variant)),
                (12, child),
            ] {
                builder
                    .ins()
                    .store(MemFlagsData::trusted(), value, node, offset);
            }
        }
        builder
            .ins()
            .store(MemFlagsData::trusted(), next_len, view_pointer, VIEW_LEN);
        let next_root = builder.ins().iadd_imm_s(next_len, -1);
        builder
            .ins()
            .store(MemFlagsData::trusted(), next_root, view_pointer, VIEW_ROOT);
        let dirty = builder.ins().iconst(types::I64, 1);
        builder
            .ins()
            .store(MemFlagsData::trusted(), dirty, view_pointer, VIEW_DIRTY);
        clear_reg(builder, regs, fused.source);
        clear_reg(builder, regs, fused.first_dst);
        clear_reg(builder, regs, fused.intermediate);
        let packed = builder.ins().iconst(types::I64, SLOT_PACKED_OBJECT);
        store_tagged(builder, regs, fused.final_dst, view, packed);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(slow);
        emit_helper_call(
            builder,
            regs,
            &affected,
            helpers.construct_pair,
            &args,
            exit,
            pc,
        );
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        continue_at(builder, pc + 3)?;
        return Ok(());
    }
    match op {
        Op::Int(dst, value) => {
            let value = builder.ins().iconst(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::Float(dst, value) => {
            let value = builder.ins().iconst(types::I64, value.to_bits() as i64);
            store_reg(builder, regs, dst, value, ScalarKind::Float);
            next(builder)?;
        }
        Op::Bool(dst, value) => {
            let value = builder.ins().iconst(types::I64, i64::from(value));
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Unit(dst) => {
            let zero = builder.ins().iconst(types::I64, 0);
            store_reg(builder, regs, dst, zero, ScalarKind::Unit);
            next(builder)?;
        }
        Op::VariantRef(dst, id, variant) => {
            if context.program.enum_variant_arity(id, variant) != Some(0) {
                return Err("native VariantRef requires a declared payload-free value".into());
            }
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    0,
                    0,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, 0),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst],
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Release(reg) => {
            emit_release_register(builder, context, pc, reg);
            next(builder)?;
        }
        Op::Cleanup(dst, plan) => {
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
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Borrow,
            },
        ) => {
            if kinds[src as usize].is_some() {
                copy_reg(builder, context, pc, dst, src, false);
            } else if context.guarded_borrows[pc] {
                let view = load_reg(builder, regs, src);
                let tag = load_tag(builder, regs, src);
                let shared =
                    builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_LIST_OBJECT);
                let shared_borrowed = builder
                    .ins()
                    .iconst(types::I64, SLOT_SHARED_INT_LIST_BORROWED);
                let borrowed = builder.ins().iconst(types::I64, SLOT_INT_LIST_BORROWED);
                let borrowed = builder.ins().select(shared, shared_borrowed, borrowed);
                store_tagged(builder, regs, dst, view, borrowed);
            } else {
                borrow_reg(builder, regs, exit, pc, dst, src);
            }
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, false);
            next(builder)?;
        }
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            copy_reg(builder, context, pc, dst, src, true);
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(_), path) if path_is_empty(program, path) => {
            next(builder)?;
        }
        Op::CheckPlace(Root::Local(root), path) => {
            let index = list_index(program, path)
                .ok_or_else(|| format!("instruction {pc} lost list-place eligibility"))?;
            emit_int_list_check(builder, context, pc, root, index);
            next(builder)?;
        }
        Op::ReadPath(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        ) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_read(builder, context, pc, dst, src, index);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-read eligibility"))?;
                let option = map_read_option(context.body, pc, dst)
                    .ok_or_else(|| format!("instruction {pc} lost its option result"))?;
                let args = [
                    state,
                    builder.ins().iconst(types::I32, dst as i64),
                    builder.ins().iconst(types::I32, src as i64),
                    builder.ins().iconst(types::I32, key as i64),
                    builder.ins().iconst(types::I32, option.0 as i64),
                ];
                emit_helper_call(
                    builder,
                    regs,
                    &[dst, src, key],
                    helpers.map_read,
                    &args,
                    exit,
                    pc,
                );
            }
            continue_at(
                builder,
                pc + if context.fused_list_reads[pc] { 2 } else { 1 },
            )?;
        }
        Op::WritePath(
            Place {
                root: Root::Local(root),
                path,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(value),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => {
            if let Some(index) = list_index(program, path) {
                emit_int_list_write(builder, context, pc, root, index, value);
            } else {
                let key = map_key(program, path)
                    .ok_or_else(|| format!("instruction {pc} lost map-write eligibility"))?;
                emit_int_map_write(builder, context, pc, root, key, value);
            }
            next(builder)?;
        }
        Op::List(dst, _, 0) => {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.list_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Closure(dst, body, captures) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, body.0 as i64),
                builder.ins().iconst(types::I32, captures as i64),
            ];
            let affected = native_regs(op, program);
            emit_helper_call(builder, regs, &affected, helpers.closure, &args, exit, pc);
            next(builder)?;
        }
        Op::Spawn(dst, src) => {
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
            next(builder)?;
        }
        Op::IterLen(dst, src) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.iter_len,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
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
        ) => {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, at as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src, at],
                helpers.iter_elem,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), start, count, 0) => {
            let body = &program
                .call_body(context.body, pc, callee)
                .ok_or_else(|| format!("instruction {pc} has an invalid function"))?;
            context.direct_functions[body.0 as usize]
                .ok_or_else(|| format!("instruction {pc} lost its native target"))?;
            if program.body(*body).param_count() != count {
                return Err(format!("instruction {pc} has an invalid argument run"));
            }
            let continuation = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("instruction {pc} falls off the end of its body"))?;
            emit_call(
                builder,
                context,
                NativeCall {
                    pc,
                    dst,
                    start,
                    count,
                    target: *body,
                },
                continuation,
            );
            return Ok(());
        }
        Op::Call(dst, Callee::Struct(id), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Struct(id),
                );
                next(builder)?;
                return Ok(());
            }
            if let Some(fused) = fused_structs[pc] {
                debug_assert_eq!(fused.construct, dst);
                debug_assert_eq!(fused.start, start);
                debug_assert_eq!(fused.count, count);
                debug_assert_eq!(fused.id, id);
                let args = [
                    state,
                    builder.ins().iconst(types::I32, fused.project as i64),
                    builder.ins().iconst(types::I32, fused.construct as i64),
                    builder.ins().iconst(types::I32, fused.local as i64),
                    builder.ins().iconst(types::I32, start as i64),
                    builder.ins().iconst(types::I32, count as i64),
                    builder.ins().iconst(types::I32, id.0 as i64),
                    builder.ins().iconst(types::I32, fused.field as i64),
                ];
                let affected: Vec<_> = [fused.project, fused.construct, fused.local]
                    .into_iter()
                    .chain(start..start + count)
                    .collect();
                emit_helper_call(
                    builder,
                    regs,
                    &affected,
                    helpers.construct_project,
                    &args,
                    exit,
                    pc,
                );
                if let Some(shuffle) = fused.shuffle {
                    emit_scalar_shuffle(builder, context, shuffle);
                }
                continue_at(builder, fused.next)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_struct,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Variant(id, variant), start, count, 0) => {
            if context.direct {
                emit_tree_construct(
                    builder,
                    context,
                    pc,
                    dst,
                    start,
                    count,
                    PackedKind::Enum(id, variant),
                );
                next(builder)?;
                return Ok(());
            }
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
                builder.ins().iconst(types::I32, count as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            let affected: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            emit_helper_call(
                builder,
                regs,
                &affected,
                helpers.construct_enum,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(_), start, 2, writebacks) => {
            let writeback = list_push_writeback(program, writebacks)
                .ok_or_else(|| format!("instruction {pc} lost list-push eligibility"))?;
            let value = start
                .checked_add(1)
                .ok_or_else(|| format!("instruction {pc} has an invalid argument run"))?;
            emit_int_list_push(builder, context, pc, dst, writeback, value, writeback);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), _, 0, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::MapNew) =>
        {
            let args = [state, builder.ins().iconst(types::I32, dst as i64)];
            emit_helper_call(builder, regs, &[dst], helpers.map_new, &args, exit, pc);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::CountOnes) =>
        {
            let value = load_reg(builder, regs, start);
            // A narrow signed word is sign-extended; count only its own width.
            let value = match kinds[start as usize] {
                Some(ScalarKind::Fixed(kind)) if kind.bits() < 64 => {
                    builder.ins().band_imm_u(value, (1i64 << kind.bits()) - 1)
                }
                _ => value,
            };
            let count = builder.ins().popcnt(value);
            store_reg(builder, regs, dst, count, ScalarKind::Int);
            next(builder)?;
        }
        Op::Call(dst, Callee::Builtin(id), start, 1, 0)
            if program
                .builtins
                .get(id.0 as usize)
                .map(|builtin| &builtin.kind)
                == Some(&Builtin::TaskJoin) =>
        {
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, start as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, start],
                helpers.task_join,
                &args,
                exit,
                pc,
            );
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        ) if list_index(program, path).is_some() => {
            let index = list_index(program, path).expect("an eligible list element");
            let (_, element) = emit_int_list_check(builder, context, pc, src, index);
            let value = builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), element, 0);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path,
                    },
                mode,
            },
        ) if path != 0 => {
            let fields = field_path(program, path)
                .ok_or_else(|| format!("instruction {pc} lost field eligibility"))?;
            let [Proj::Field(field)] = fields else {
                emit_field_path_helper(builder, context, pc, dst, src, path, mode);
                next(builder)?;
                return Ok(());
            };
            let source_tag = load_tag(builder, regs, src);
            let tree = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            let scalar_schemas = context
                .tree_schemas
                .iter()
                .enumerate()
                .filter(|(_, schema)| {
                    schema.nested == u32::MAX
                        && *field < schema.fields
                        && schema.scalar_field(*field)
                })
                .map(|(schema, _)| schema)
                .collect::<Vec<_>>();
            if context.body.scalar_results[pc].is_none() && !scalar_schemas.is_empty() {
                let tagged = builder.create_block();
                builder.ins().brif(tree, tagged, &[], slow, &[]);
                builder.switch_to_block(tagged);
                let handle = load_reg(builder, regs, src);
                let scalar =
                    emit_tree_field_is_scalar(builder, context, handle, *field, &scalar_schemas);
                builder.ins().brif(scalar, slow, &[], fast, &[]);
            } else {
                builder.ins().brif(tree, fast, &[], slow, &[]);
            }
            builder.switch_to_block(fast);
            emit_tree_project(builder, context, pc, dst, src, *field);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(slow);
            emit_field_path_helper(builder, context, pc, dst, src, path, mode);
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::IsVariant(dst, src, id, variant) => {
            let source_tag = load_tag(builder, regs, src);
            let owned = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_OBJECT);
            let borrowed = builder
                .ins()
                .icmp_imm_s(IntCC::Equal, source_tag, SLOT_TREE_BORROWED);
            let tree = builder.ins().bor(owned, borrowed);
            let fast = builder.create_block();
            let slow = builder.create_block();
            let joined = builder.create_block();
            builder.ins().brif(tree, fast, &[], slow, &[]);

            builder.switch_to_block(fast);
            emit_tree_is_variant(builder, context, dst, src, id, variant);
            builder.ins().jump(joined, &[]);

            builder.switch_to_block(slow);
            let args = [
                state,
                builder.ins().iconst(types::I32, dst as i64),
                builder.ins().iconst(types::I32, src as i64),
                builder.ins().iconst(types::I32, id.0 as i64),
                builder.ins().iconst(types::I32, variant as i64),
            ];
            emit_helper_call(
                builder,
                regs,
                &[dst, src],
                helpers.is_variant,
                &args,
                exit,
                pc,
            );
            builder.ins().jump(joined, &[]);
            builder.switch_to_block(joined);
            next(builder)?;
        }
        Op::AddInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().sadd_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().ssub_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::SubOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulInt(dst, a, b) => {
            let a = load_reg(builder, regs, a);
            let b = load_reg(builder, regs, b);
            let (value, overflow) = builder.ins().smul_overflow(a, b);
            trap_if(builder, context, overflow, pc, NativeTrapKind::MulOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                context
                    .sign
                    .upper_bound_at(pc, src)
                    .and_then(|bound| bound.checked_add(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().iadd_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().sadd_overflow(value, immediate);
                trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::SubIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let immediate = builder.ins().iconst(types::I64, immediate);
            let (value, overflow) = builder.ins().ssub_overflow(value, immediate);
            trap_if(builder, context, overflow, pc, NativeTrapKind::SubOverflow);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::MulIntImm(dst, src, immediate) => {
            let value = load_reg(builder, regs, src);
            let proven = u64::try_from(immediate).ok().is_some_and(|immediate| {
                context
                    .sign
                    .upper_bound_at(pc, src)
                    .and_then(|bound| bound.checked_mul(immediate))
                    .is_some_and(|bound| bound <= i64::MAX as u64)
            });
            let value = if proven {
                builder.ins().imul_imm_s(value, immediate)
            } else {
                let immediate = builder.ins().iconst(types::I64, immediate);
                let (value, overflow) = builder.ins().smul_overflow(value, immediate);
                trap_if(builder, context, overflow, pc, NativeTrapKind::MulOverflow);
                value
            };
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::DivInt(dst, a, b) => {
            emit_div(builder, context, pc, dst, (a, b), false);
            next(builder)?;
        }
        Op::RemInt(dst, a, b) => {
            emit_div(builder, context, pc, dst, (a, b), true);
            next(builder)?;
        }
        Op::DivIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), false);
            next(builder)?;
        }
        Op::RemIntImm(dst, src, value) => {
            emit_div_imm(builder, context, pc, dst, (src, value), true);
            next(builder)?;
        }
        Op::NegInt(dst, src) => {
            let value = load_reg(builder, regs, src);
            let minimum = builder.ins().iconst(types::I64, i64::MIN);
            let overflow = builder.ins().icmp(IntCC::Equal, value, minimum);
            trap_if(builder, context, overflow, pc, NativeTrapKind::NegOverflow);
            let value = builder.ins().ineg(value);
            store_reg(builder, regs, dst, value, ScalarKind::Int);
            next(builder)?;
        }
        Op::AddFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Add);
            next(builder)?;
        }
        Op::SubFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Sub);
            next(builder)?;
        }
        Op::MulFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Mul);
            next(builder)?;
        }
        Op::DivFloat(dst, a, b) => {
            emit_float(builder, context, pc, dst, (a, b), FloatOp::Div);
            next(builder)?;
        }
        Op::NegFloat(dst, src) => {
            let value = load_float(builder, regs, src);
            let value = builder.ins().fneg(value);
            store_float(builder, regs, dst, value);
            next(builder)?;
        }
        Op::Number(dst, index) => {
            let number = native_number(program, index)
                .ok_or_else(|| format!("native Number {index} is not a machine word"))?;
            let value = builder.ins().iconst(types::I64, number.bits());
            store_reg(builder, regs, dst, value, number.kind());
            next(builder)?;
        }
        Op::Numeric(dst, a, b, numeric) => {
            emit_numeric(builder, context, pc, dst, (a, Some(b)), numeric);
            next(builder)?;
        }
        Op::NumericUnary(dst, src, numeric) => {
            emit_numeric(builder, context, pc, dst, (src, None), numeric);
            next(builder)?;
        }
        Op::Not(dst, src) => {
            let value = load_reg(builder, regs, src);
            let value = builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Eq(dst, a, b) | Op::Ne(dst, a, b) => {
            let value = emit_equality(builder, context, pc, a, b, matches!(op, Op::Ne(..)));
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Lt(dst, a, b) | Op::Le(dst, a, b) | Op::Gt(dst, a, b) | Op::Ge(dst, a, b) => {
            let (integer, float) = match op {
                Op::Lt(..) => (IntCC::SignedLessThan, FloatCC::LessThan),
                Op::Le(..) => (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
                Op::Gt(..) => (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
                Op::Ge(..) => (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
                _ => unreachable!(),
            };
            let value = emit_ordering(builder, context, pc, a, b, integer, float);
            let value = builder.ins().uextend(types::I64, value);
            store_reg(builder, regs, dst, value, ScalarKind::Bool);
            next(builder)?;
        }
        Op::Jump(target) => {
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
        }
        Op::JumpIfFalse(reg, target) | Op::JumpIfTrue(reg, target) => {
            let target = targets.branch(pc, target)?;
            let fallthrough = targets
                .get(pc, pc + 1)
                .ok_or_else(|| format!("branch {pc} falls off the end of its body"))?;
            {
                let value = load_reg(builder, regs, reg);
                let condition = if matches!(op, Op::JumpIfTrue(..)) {
                    IntCC::NotEqual
                } else {
                    IntCC::Equal
                };
                let taken = builder.ins().icmp_imm_s(condition, value, 0);
                builder.ins().brif(taken, target, &[], fallthrough, &[]);
            }
        }
        Op::JumpIfIntGe(value, limit, target) => {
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
        }
        Op::IncrementInt(reg, target) => {
            let value = load_reg(builder, regs, reg);
            let value = if context.guards.step_fits(pc, reg) {
                builder.ins().iadd_imm_s(value, 1)
            } else {
                let one = builder.ins().iconst(types::I64, 1);
                let (value, overflow) = builder.ins().sadd_overflow(value, one);
                trap_if(builder, context, overflow, pc, NativeTrapKind::AddOverflow);
                value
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
        }
        Op::Return(reg) if regs.direct_entry => {
            emit_direct_return(builder, context, pc, reg);
        }
        Op::Return(reg) => {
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
        _ => return Err(format!("instruction {pc} lost scalar eligibility")),
    }
    let _ = kinds;
    Ok(())
}

pub(super) fn emit_vm_fallback(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    exit: Value,
    pc: usize,
) {
    emit_vm_exit(builder, regs, exit, pc, STATUS_VM_FALLBACK);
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

/// A direct call's return: the result in machine registers when the frame
/// owns nothing else and the result is one its caller can hold, and the
/// trampoline's return from the resumable entry otherwise.
fn emit_direct_return(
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

pub(super) fn fallback_if(
    builder: &mut FunctionBuilder<'_>,
    regs: &NativeRegisters,
    condition: Value,
    exit: Value,
    pc: usize,
) {
    exit_if(builder, regs, condition, exit, pc, STATUS_VM_FALLBACK);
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

/// The register copy a fused struct projection absorbed, lowered as `emit_op` lowers it.
fn emit_scalar_shuffle(builder: &mut FunctionBuilder<'_>, context: EmitContext<'_>, pc: usize) {
    let (dst, src, take) = match context.body.code[pc] {
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => (dst, src, false),
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => (dst, src, true),
        op => unreachable!("fused struct projections absorb only register copies, not {op:?}"),
    };
    copy_reg(builder, context, pc, dst, src, take);
}

fn copy_reg(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    pc: usize,
    dst: Reg,
    src: Reg,
    take: bool,
) {
    let EmitContext { regs, exit, .. } = context;

    let kind = direct_scalar_kind_at(context, pc, src);
    if kind.is_none() && !take {
        let cloned = builder.create_block();
        let scalar = builder.create_block();
        let joined = builder.create_block();
        let tag = load_tag(builder, regs, src);
        let scalar_tag = builder.ins().iadd_imm_s(tag, -SLOT_INT);
        let scalar_source = builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, scalar_tag, 4);
        let tree_source = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
        let direct_source = builder.ins().bor(scalar_source, tree_source);
        let dst_tag = load_tag(builder, regs, dst);
        let generic_object = builder.ins().icmp_imm_s(IntCC::Equal, dst_tag, SLOT_OBJECT);
        let int_list = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_LIST_OBJECT);
        let shared_int_list =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_LIST_OBJECT);
        let int_map = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_INT_MAP_OBJECT);
        let shared_int_map =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, dst_tag, SLOT_SHARED_INT_MAP_OBJECT);
        let owned = builder.ins().bor(generic_object, int_list);
        let owned = builder.ins().bor(owned, shared_int_list);
        let owned = builder.ins().bor(owned, int_map);
        let owned = builder.ins().bor(owned, shared_int_map);
        let destination_clear = builder.ins().icmp_imm_s(IntCC::Equal, owned, 0);
        let direct_source = builder.ins().band(direct_source, destination_clear);
        builder.ins().brif(direct_source, scalar, &[], cloned, &[]);

        builder.switch_to_block(scalar);
        let value = load_reg(builder, regs, src);
        store_tagged(builder, regs, dst, value, tag);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(cloned);
        emit_clone_object(builder, context, pc, dst, src);
        builder.ins().jump(joined, &[]);

        builder.switch_to_block(joined);
        return;
    }
    if let Some(kind) = kind {
        let value = load_reg(builder, regs, src);
        if take {
            clear_reg(builder, regs, src);
        }
        store_reg(builder, regs, dst, value, kind);
        return;
    }
    let tag = load_tag(builder, regs, src);
    let uninitialized = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_UNINIT);
    let opaque = builder.ins().icmp_imm_s(IntCC::Equal, tag, SLOT_OPAQUE);
    let unsupported = builder.ins().bor(uninitialized, opaque);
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
    let int_map_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_OBJECT);
    let int_map_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_INT_MAP_BORROWED);
    let shared_int_map_object =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_OBJECT);
    let shared_int_map_borrowed =
        builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tag, SLOT_SHARED_INT_MAP_BORROWED);
    let tree_object = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_OBJECT);
    let tree_borrowed = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, tag, SLOT_TREE_BORROWED);
    let object = builder.ins().bor(object, int_object);
    let object = builder.ins().bor(object, shared_int_object);
    let object = builder.ins().bor(object, int_map_object);
    let object = builder.ins().bor(object, shared_int_map_object);
    let object = builder.ins().bor(object, tree_object);
    let borrowed = builder.ins().bor(borrowed, int_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_borrowed);
    let borrowed = builder.ins().bor(borrowed, int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, shared_int_map_borrowed);
    let borrowed = builder.ins().bor(borrowed, tree_borrowed);
    let unsupported = if take {
        builder.ins().bor(unsupported, borrowed)
    } else {
        let unsupported = builder.ins().bor(unsupported, object);
        builder.ins().bor(unsupported, borrowed)
    };
    fallback_if(builder, regs, unsupported, exit, pc);
    let value = load_reg(builder, regs, src);
    if take {
        clear_reg(builder, regs, src);
    }
    store_tagged(builder, regs, dst, value, tag);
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

    fn branch(&self, from: usize, target: u32) -> Result<Block, String> {
        self.get(from, target as usize)
            .ok_or_else(|| format!("branch target {target} is outside its body"))
    }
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

pub(super) fn register_offset(reg: Reg) -> i32 {
    i32::try_from(reg as i64 * size_of::<i64>() as i64 * 2)
        .expect("a body register offset fits i32")
}

pub(super) fn initialized_offset(reg: Reg) -> i32 {
    register_offset(reg) + size_of::<i64>() as i32
}
