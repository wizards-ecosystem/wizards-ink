use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use cranelift::codegen::ir::{BlockArg, MemFlagsData};
use cranelift::frontend::Variable;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, Value, types};

use crate::SlotTag;
use wizexec::native::SLOT_KIND_MASK;
use wizir::builtin::Builtin;
use wizir::code::Program;
use wizir::code::{BodyId, Mode as OperandMode, Op, Reg, Root};
use wizir::ids::BuiltinId;

use super::eligibility::{DirectParameterKind, path_is_empty};
use super::emit::{store_exit, tag_offset, value_offset};
use super::{
    EXIT_FUEL, EXIT_PC, EXIT_STATUS, EXIT_TRAP, EXIT_TRAP_BODY, SLOT_OPAQUE, SLOT_UNINIT,
    STATUS_FINISHED, STATUS_HANDOFF,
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
    standalone: bool,
    pub(super) handoffs: RefCell<Vec<usize>>,
    /// One cold exit per instruction and kind, which every exit of that kind at the instruction shares.
    /// `None` is the instruction's call request to the trampoline, which takes a summary value and tag.
    exits: RefCell<HashMap<(usize, Option<ExitKind>), Block>>,
    returned: Cell<Option<Block>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ExitKind {
    /// Publishes the instruction's live and owning registers and returns a status.
    Suspend,
    /// Publishes what the instruction's unwinding needs and returns a trap.
    Trap,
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
            standalone,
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
            standalone,
            handoffs: RefCell::new(Vec::new()),
            exits: RefCell::new(HashMap::new()),
            returned: Cell::new(None),
        }
    }

    /// Leaves for `pc`'s shared exit of `kind` when `condition` holds, passing `code` (a status
    /// or a trap), and continues in a fresh block otherwise.
    pub(super) fn exit_if(
        &self,
        builder: &mut FunctionBuilder<'_>,
        condition: Value,
        exit: Value,
        (pc, kind): (usize, ExitKind),
        code: u32,
    ) {
        let continued = builder.create_block();
        let code = builder.ins().iconst(types::I32, i64::from(code));
        let (target, fresh) = self.shared_exit(builder, pc, Some(kind));
        builder
            .ins()
            .brif(condition, target, &[BlockArg::Value(code)], continued, &[]);
        if fresh {
            self.fill_exit(builder, exit, pc, kind, target);
        }
        builder.switch_to_block(continued);
    }

    /// Leaves for `pc`'s shared exit of `kind` unconditionally, passing `code`.
    pub(super) fn exit(
        &self,
        builder: &mut FunctionBuilder<'_>,
        exit: Value,
        (pc, kind): (usize, ExitKind),
        code: u32,
    ) {
        let code = builder.ins().iconst(types::I32, i64::from(code));
        let (target, fresh) = self.shared_exit(builder, pc, Some(kind));
        builder.ins().jump(target, &[BlockArg::Value(code)]);
        if fresh {
            self.fill_exit(builder, exit, pc, kind, target);
        }
    }

    /// `pc`'s call request, which takes the summary value and tag, and whether it is still to be filled.
    pub(super) fn call_exit(&self, builder: &mut FunctionBuilder<'_>, pc: usize) -> (Block, bool) {
        self.shared_exit(builder, pc, None)
    }

    fn shared_exit(
        &self,
        builder: &mut FunctionBuilder<'_>,
        pc: usize,
        kind: Option<ExitKind>,
    ) -> (Block, bool) {
        let mut exits = self.exits.borrow_mut();
        if let Some(block) = exits.get(&(pc, kind)) {
            return (*block, false);
        }
        let block = builder.create_block();
        if kind.is_none() {
            builder.append_block_param(block, types::I64);
        }
        builder.append_block_param(block, types::I32);
        builder.set_cold_block(block);
        exits.insert((pc, kind), block);
        (block, true)
    }

    fn fill_exit(
        &self,
        builder: &mut FunctionBuilder<'_>,
        exit: Value,
        pc: usize,
        kind: ExitKind,
        block: Block,
    ) {
        builder.switch_to_block(block);
        let code = builder.block_params(block)[0];
        match kind {
            ExitKind::Suspend => {
                self.spill_published(builder, pc);
                self.spill_fuel(builder, exit);
                store_exit(builder, exit, EXIT_STATUS, code);
            }
            ExitKind::Trap => {
                self.spill_live(builder, &self.unwind[pc]);
                self.spill_fuel(builder, exit);
                self.store_trap_body(builder, exit);
                store_exit(builder, exit, EXIT_TRAP, code);
                let finished = builder.ins().iconst(types::I32, i64::from(STATUS_FINISHED));
                store_exit(builder, exit, EXIT_STATUS, finished);
            }
        }
        let pc = builder.ins().iconst(types::I32, pc as i64);
        store_exit(builder, exit, EXIT_PC, pc);
        self.return_control(builder);
    }

    pub(super) fn handoff_if(
        &self,
        builder: &mut FunctionBuilder<'_>,
        condition: Value,
        exit: Value,
        pc: usize,
    ) {
        debug_assert!(self.direct_entry);
        self.exit_if(
            builder,
            condition,
            exit,
            (pc, ExitKind::Suspend),
            STATUS_HANDOFF,
        );
        let mut handoffs = self.handoffs.borrow_mut();
        if !handoffs.contains(&pc) {
            handoffs.push(pc);
        }
    }

    pub(super) fn value(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        builder.use_var(self.values[reg as usize])
    }

    pub(super) fn tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
        let tag = self.raw_tag(builder, reg);
        if self.standalone {
            builder.ins().band_imm_u(tag, SLOT_KIND_MASK)
        } else {
            tag
        }
    }

    pub(super) fn raw_tag(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) -> Value {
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
            self.spill_one(builder, reg);
        }
    }

    fn spill_one(&self, builder: &mut FunctionBuilder<'_>, reg: Reg) {
        let value = self.value(builder, reg);
        let tag = self.raw_tag(builder, reg);
        builder
            .ins()
            .store(MemFlagsData::trusted(), value, self.base, value_offset(reg));
        builder
            .ins()
            .store(MemFlagsData::trusted(), tag, self.base, tag_offset(reg));
    }

    pub(super) fn spill_published(&self, builder: &mut FunctionBuilder<'_>, pc: usize) {
        self.spill_live(builder, &self.published[pc]);
    }

    pub(super) fn spill_live(&self, builder: &mut FunctionBuilder<'_>, live: &[bool]) {
        debug_assert_eq!(live.len(), self.values.len());
        for (reg, live) in live.iter().copied().enumerate() {
            if live {
                self.spill_one(builder, reg as Reg);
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

    /// Every exit returns through one block, so the frame's epilogue is emitted once.
    pub(super) fn return_control(&self, builder: &mut FunctionBuilder<'_>) {
        if let Some(returned) = self.returned.get() {
            builder.ins().jump(returned, &[]);
            return;
        }
        let returned = builder.create_block();
        self.returned.set(Some(returned));
        builder.ins().jump(returned, &[]);
        builder.switch_to_block(returned);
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
    pub(super) standalone: bool,
}

pub(super) struct DirectEntry<'arguments> {
    pub(super) fuel: Value,
    pub(super) arguments: &'arguments [Value],
    pub(super) kinds: &'arguments [DirectParameterKind],
}

pub(super) fn native_regs(op: Op, program: &Program) -> Vec<Reg> {
    op.effects(program.tables())
        .accesses
        .into_iter()
        .map(|(reg, _)| reg)
        .collect()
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
