use std::cell::RefCell;

use cranelift::codegen::ir::MemFlagsData;
use cranelift::frontend::Variable;
use cranelift::prelude::{FunctionBuilder, InstBuilder, Value, types};

use crate::SlotTag;
use wizexec::native::builtin_writeback;
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::code::{
    BodyId, Callee, CaptureSrc, Mode as OperandMode, Op, Proj, Reg, Root, local_operand,
    local_place, operand, unary,
};
use wizir::ids::BuiltinId;

use super::eligibility::{DirectParameterKind, path_is_empty};
use super::emit::{store_exit, tag_offset, value_offset};
use super::{
    EXIT_FUEL, EXIT_PC, EXIT_STATUS, EXIT_TRAP_BODY, SLOT_OPAQUE, SLOT_UNINIT, STATUS_HANDOFF,
};

pub(super) struct NativeRegisters {
    pub(super) base: Value,
    values: Vec<Variable>,
    tags: Vec<Variable>,
    fuel: Variable,
    pub(super) body_id: BodyId,
    /// Per instruction: every live register and every register that may own a value.
    pub(super) published: Vec<Vec<bool>>,
    pub(super) unwind: Vec<Vec<bool>>,
    /// A direct entry returns its result in machine registers and marks every other exit with an opaque tag.
    pub(super) direct_entry: bool,
    pub(super) handoffs: RefCell<Vec<usize>>,
}

impl NativeRegisters {
    pub(super) fn new(builder: &mut FunctionBuilder<'_>, init: NativeRegisterInit<'_>) -> Self {
        let NativeRegisterInit {
            base,
            exit,
            body_id,
            count,
            published,
            unwind,
            direct_entry,
        } = init;
        let mut values = Vec::with_capacity(count as usize);
        let mut tags = Vec::with_capacity(count as usize);
        let mut arguments = direct_entry
            .as_ref()
            .map(|entry| entry.arguments.iter().copied());
        for reg in 0..count {
            let value_var = builder.declare_var(types::I64);
            let tag_var = builder.declare_var(types::I64);
            let (value, tag) = match (&direct_entry, &mut arguments) {
                (Some(entry), Some(arguments)) => {
                    initial_direct_register(builder, entry.kinds.get(reg as usize), arguments)
                }
                _ => (
                    builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        base,
                        value_offset(reg),
                    ),
                    builder
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), base, tag_offset(reg)),
                ),
            };
            builder.def_var(value_var, value);
            builder.def_var(tag_var, tag);
            values.push(value_var);
            tags.push(tag_var);
        }
        let fuel = builder.declare_var(types::I32);
        let initial_fuel = match &direct_entry {
            Some(entry) => entry.fuel,
            None => builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), exit, EXIT_FUEL),
        };
        builder.def_var(fuel, initial_fuel);
        Self {
            base,
            values,
            tags,
            fuel,
            body_id,
            published,
            unwind,
            direct_entry: direct_entry.is_some(),
            handoffs: RefCell::new(Vec::new()),
        }
    }

    pub(super) fn handoff_if(
        &self,
        builder: &mut FunctionBuilder<'_>,
        condition: Value,
        exit: Value,
        pc: usize,
    ) {
        debug_assert!(self.direct_entry);
        let handoff = builder.create_block();
        let continued = builder.create_block();
        builder.set_cold_block(handoff);
        builder.ins().brif(condition, handoff, &[], continued, &[]);
        builder.switch_to_block(handoff);
        self.spill_published(builder, pc);
        self.spill_fuel(builder, exit);
        let pc_value = builder.ins().iconst(types::I32, pc as i64);
        store_exit(builder, exit, EXIT_PC, pc_value);
        let status = builder.ins().iconst(types::I32, i64::from(STATUS_HANDOFF));
        store_exit(builder, exit, EXIT_STATUS, status);
        self.return_control(builder);
        builder.switch_to_block(continued);
        let mut handoffs = self.handoffs.borrow_mut();
        if !handoffs.contains(&pc) {
            handoffs.push(pc);
        }
    }

    pub(super) fn value(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.values[reg as usize])
    }

    pub(super) fn tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.tags[reg as usize])
    }

    pub(super) fn set(
        &self,
        builder: &mut FunctionBuilder<'_>,
        reg: Reg,
        value: Value,
        tag: Value,
    ) {
        builder.def_var(self.values[reg as usize], value);
        builder.def_var(self.tags[reg as usize], tag);
    }

    pub(super) fn clear(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) {
        let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
        builder.def_var(self.tags[reg as usize], tag);
    }

    pub(super) fn spill(
        &self,
        builder: &mut FunctionBuilder<'_>,
        selected: impl IntoIterator<Item = Reg>,
    ) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = self.value(builder, reg);
            let tag = self.tag(builder, reg);
            builder
                .ins()
                .store(MemFlagsData::trusted(), value, self.base, value_offset(reg));
            builder
                .ins()
                .store(MemFlagsData::trusted(), tag, self.base, tag_offset(reg));
        }
    }

    pub(super) fn spill_published(&self, builder: &mut FunctionBuilder<'_>, pc: usize) {
        self.spill_live(builder, &self.published[pc]);
    }

    pub(super) fn spill_live(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        debug_assert_eq!(live.len(), self.values.len());
        for (reg, live) in live.iter().copied().enumerate() {
            if live {
                self.spill(builder, [reg as Reg]);
            } else {
                let tag = builder.ins().iconst(types::I64, SLOT_UNINIT);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    tag,
                    self.base,
                    tag_offset(reg as Reg),
                );
            }
        }
    }

    pub(super) fn spill_return(
        &self,
        builder: &mut FunctionBuilder<'_>,
        live: &[bool],
        params: u32,
    ) {
        let mut retained = live.to_vec();
        retained[..params as usize].fill(true);
        self.spill_live(builder, &retained);
    }

    pub(super) fn return_control(&self, builder: &mut FunctionBuilder<'_>) {
        if self.direct_entry {
            let value = builder.ins().iconst(types::I64, 0);
            let opaque = builder.ins().iconst(types::I64, SLOT_OPAQUE);
            builder.ins().return_(&[value, opaque]);
        } else {
            builder.ins().return_(&[]);
        }
    }

    /// The fuel left travels above the tag.
    pub(super) fn return_value(&self, builder: &mut FunctionBuilder<'_>, value: Value, tag: Value) {
        debug_assert!(self.direct_entry);
        let fuel = self.fuel(builder);
        let fuel = builder.ins().uextend(types::I64, fuel);
        let fuel = builder.ins().ishl_imm_u(fuel, 32);
        let metadata = builder.ins().bor(tag, fuel);
        builder.ins().return_(&[value, metadata]);
    }

    pub(super) fn store_trap_body(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let body = builder.ins().iconst(types::I32, i64::from(self.body_id.0));
        store_exit(builder, exit, EXIT_TRAP_BODY, body);
    }

    pub(super) fn reload(
        &self,
        builder: &mut FunctionBuilder<'_>,
        selected: impl IntoIterator<Item = Reg>,
    ) {
        let mut seen = vec![false; self.values.len()];
        for reg in selected {
            if std::mem::replace(&mut seen[reg as usize], true) {
                continue;
            }
            let value = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                value_offset(reg),
            );
            let tag = builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                self.base,
                tag_offset(reg),
            );
            builder.def_var(self.values[reg as usize], value);
            builder.def_var(self.tags[reg as usize], tag);
        }
    }

    pub(super) fn fuel(&self, builder: &mut FunctionBuilder<'_>) -> Value {
        builder.use_var(self.fuel)
    }

    pub(super) fn set_fuel(&self, builder: &mut FunctionBuilder<'_>, value: Value) {
        builder.def_var(self.fuel, value);
    }

    pub(super) fn spill_fuel(&self, builder: &mut FunctionBuilder<'_>, exit: Value) {
        let fuel = self.fuel(builder);
        store_exit(builder, exit, EXIT_FUEL, fuel);
    }
}

pub(super) struct NativeRegisterInit<'direct_entry> {
    pub(super) base: Value,
    pub(super) exit: Value,
    pub(super) body_id: BodyId,
    pub(super) count: u32,
    pub(super) published: Vec<Vec<bool>>,
    pub(super) unwind: Vec<Vec<bool>>,
    pub(super) direct_entry: Option<DirectEntry<'direct_entry>>,
}

pub(super) struct DirectEntry<'arguments> {
    pub(super) fuel: Value,
    pub(super) arguments: &'arguments [Value],
    pub(super) kinds: &'arguments [DirectParameterKind],
}

pub(super) fn native_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Assign(..)
        | Op::Load(..)
        | Op::Store(..)
        | Op::CheckPlace(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::TupleWrite(..) => place_op_regs(op, program),
        Op::Decompose(dst, local_operand!(src, OperandMode::Move), _) => vec![dst, src],
        Op::Decompose(dst, operand!(Root::Capture(_), 0, OperandMode::Move), _) => vec![dst],
        Op::Call(..) => call_regs(op, program),
        Op::Cleanup(scratch, plan) => std::iter::once(scratch)
            .chain(
                program.cleanups[plan as usize]
                    .entries
                    .iter()
                    .map(|drop| drop.slot),
            )
            .collect(),
        Op::Int(reg, _)
        | Op::Float(reg, _)
        | Op::Bool(reg, _)
        | Op::Unit(reg)
        | Op::VariantRef(reg, _, _)
        | Op::FnRef(reg, _)
        | Op::StructCtorRef(reg, _)
        | Op::Release(reg)
        | Op::JumpIfFalse(reg, _)
        | Op::JumpIfTrue(reg, _)
        | Op::IncrementInt(reg, _)
        | Op::CallDefault(reg, _)
        | Op::ConstRef(reg, _)
        | Op::Number(reg, _)
        | Op::None(reg)
        | Op::Str(reg, _)
        | Op::Panic(reg)
        | Op::Return(reg) => vec![reg],
        Op::Concat(dst, start, count)
        | Op::List(dst, start, count)
        | Op::Tuple(dst, start, count) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        #[expect(
            clippy::unnested_or_patterns,
            reason = "the vm::code pattern macros expand to or-patterns; expanding them here would repeat their lists"
        )]
        unary!(dst, src)
        | Op::Spawn(dst, src)
        | Op::IterLen(dst, src)
        | Op::IterAdvance(dst, src)
        | Op::IsVariant(dst, src, _, _)
        | Op::Format(dst, src, _)
        | Op::Some(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move)) => {
            vec![dst, src]
        }
        Op::Closure(dst, _, captures) => std::iter::once(dst)
            .chain(closure_source_regs(program, captures))
            .collect(),
        Op::Supervise(dst, closure, policy) => [dst, closure].into_iter().chain(policy).collect(),
        Op::MapLit(dst, start, pairs, _) => std::iter::once(dst)
            .chain(start..start + pairs * 2)
            .collect(),
        Op::IterElem(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move), at) => {
            vec![dst, src, at]
        }
        Op::AddInt(dst, a, b)
        | Op::SubInt(dst, a, b)
        | Op::MulInt(dst, a, b)
        | Op::DivInt(dst, a, b)
        | Op::RemInt(dst, a, b)
        | Op::AddFloat(dst, a, b)
        | Op::SubFloat(dst, a, b)
        | Op::MulFloat(dst, a, b)
        | Op::DivFloat(dst, a, b)
        | Op::Numeric(dst, a, b, _)
        | Op::Eq(dst, a, b)
        | Op::Ne(dst, a, b)
        | Op::Lt(dst, a, b)
        | Op::Le(dst, a, b)
        | Op::Gt(dst, a, b)
        | Op::Ge(dst, a, b) => vec![dst, a, b],
        Op::JumpIfIntGe(value, limit, _) => vec![value, limit],
        _ => Vec::new(),
    }
}

pub(super) fn is_builtin(program: &Program, id: BuiltinId, kind: Builtin) -> bool {
    program
        .world
        .builtins
        .get(id.0 as usize)
        .map(|builtin| builtin.row.kind)
        == Some(kind)
}

pub(super) fn list_push_writeback(program: &Program, writebacks: u32) -> Option<Reg> {
    let [writeback] = program.writebacks.get(writebacks as usize)?.as_slice() else {
        return None;
    };
    let Root::Local(root) = writeback.source.place.root else {
        return None;
    };
    (writeback.param == 0
        && writeback.source.mode == OperandMode::Move
        && path_is_empty(program, writeback.source.place.path))
    .then_some(root)
}

fn initial_direct_register(
    builder: &mut FunctionBuilder<'_>,
    kind: Option<&DirectParameterKind>,
    arguments: &mut std::iter::Copied<std::slice::Iter<'_, Value>>,
) -> (Value, Value) {
    let Some(kind) = kind else {
        return (
            builder.ins().iconst(types::I64, 0),
            builder.ins().iconst(types::I64, SLOT_UNINIT),
        );
    };
    let value = arguments.next().expect("a direct argument per parameter");
    let tag = match kind {
        DirectParameterKind::Scalar(kind) => builder.ins().iconst(types::I64, kind.tag()),
        DirectParameterKind::Block | DirectParameterKind::Tagged => {
            arguments.next().expect("a tagged direct argument")
        }
    };
    (value, tag)
}

fn place_op_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Load(dst, local_operand!(src, path, _)) if path != 0 => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path))
            .collect(),
        Op::Assign(dst, local_operand!(src, OperandMode::Copy | OperandMode::Move))
        | Op::Load(
            dst,
            local_operand!(
                src,
                OperandMode::Copy | OperandMode::Borrow | OperandMode::Move
            ),
        )
        | Op::Store(
            local_place!(dst),
            local_operand!(src, OperandMode::Copy | OperandMode::Move),
        ) => vec![dst, src],
        Op::Load(dst, operand!(Root::Capture(_), path, _)) => std::iter::once(dst)
            .chain(path_regs(program, path))
            .collect(),
        Op::Store(
            wizir::code::Place {
                root: Root::Capture(_),
                ..
            },
            local_operand!(src, _),
        ) => vec![src],
        Op::WritePath(
            wizir::code::Place {
                root: Root::Capture(_),
                path,
            },
            local_operand!(src, _),
        ) => std::iter::once(src)
            .chain(path_regs(program, path))
            .collect(),
        Op::CheckPlace(Root::Capture(_), path) => path_regs(program, path).collect(),
        Op::TupleWrite(root, path, source, _, _) => {
            let destination = match root {
                Root::Local(reg) => Some(reg),
                Root::Capture(_) => None,
            };
            std::iter::once(source)
                .chain(destination)
                .chain(path_regs(program, path))
                .collect()
        }
        Op::CheckPlace(Root::Local(root), path) => std::iter::once(root)
            .chain(path_regs(program, path))
            .collect(),
        Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) => std::iter::once(dst)
            .chain(std::iter::once(src))
            .chain(path_regs(program, path))
            .collect(),
        Op::WritePath(
            local_place!(root, path),
            local_operand!(value, OperandMode::Copy | OperandMode::Move),
        ) => std::iter::once(root)
            .chain(std::iter::once(value))
            .chain(path_regs(program, path))
            .collect(),
        _ => Vec::new(),
    }
}

fn call_regs(op: Op, program: &Program) -> Vec<Reg> {
    match op {
        Op::Call(dst, Callee::Value(callee) | Callee::Bound(callee, _), start, count, _) => {
            [dst, callee]
                .into_iter()
                .chain(start..start + count)
                .collect()
        }
        Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 1..) => {
            op.effects(program.tables()).changes().collect()
        }
        Op::Call(dst, Callee::Struct(_) | Callee::Variant(_, _), start, count, 0) => {
            std::iter::once(dst).chain(start..start + count).collect()
        }
        Op::Call(dst, Callee::Builtin(_), start, count, _) => {
            let mut registers: Vec<_> = std::iter::once(dst).chain(start..start + count).collect();
            if let Some(entry) = builtin_writeback(program, op) {
                let place = entry.source.place;
                if let Root::Local(root) = place.root {
                    registers.push(root);
                }
                registers.extend(path_regs(program, place.path));
            }
            registers
        }
        _ => Vec::new(),
    }
}

fn closure_source_regs(program: &Program, captures: u32) -> impl Iterator<Item = Reg> + '_ {
    program
        .captures
        .get(captures as usize)
        .into_iter()
        .flatten()
        .filter_map(|source| match source {
            CaptureSrc::Shared(Root::Local(reg))
            | CaptureSrc::Boxed(Root::Local(reg))
            | CaptureSrc::Snapshot(local_operand!(reg, OperandMode::Copy | OperandMode::Move)) => {
                Some(*reg)
            }
            _ => None,
        })
}

fn path_regs(program: &Program, path: u32) -> impl Iterator<Item = Reg> + '_ {
    program
        .paths
        .get(path as usize)
        .into_iter()
        .flatten()
        .filter_map(|projection| match projection {
            Proj::Index(reg) | Proj::Key(reg) | Proj::Slice(reg) => Some(*reg),
            Proj::Field(_) => None,
        })
}
