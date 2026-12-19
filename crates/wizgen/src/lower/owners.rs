use std::collections::BTreeMap;

use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{Block, FunctionBuilder, InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::code::{Reg, Type};

use super::body::Emit;

pub(super) struct Owners {
    offsets: BTreeMap<Reg, i32>,
    init: Block,
    start: Block,
    base: Value,
    exit: Block,
}

impl Owners {
    pub(super) fn new(b: &mut FunctionBuilder<'_>) -> Self {
        let init = b.create_block();
        let start = b.create_block();
        let exit = b.create_block();
        let base = b.append_block_param(start, types::I64);
        b.append_block_params_for_function_returns(exit);
        b.ins().jump(init, &[]);
        b.switch_to_block(start);
        Self {
            offsets: BTreeMap::new(),
            init,
            start,
            base,
            exit,
        }
    }

    pub(super) fn reserve(&mut self, reg: Reg) -> i32 {
        let index = self.offsets.len();
        *self.offsets.entry(reg).or_insert_with(|| {
            i32::try_from(index * 8).expect("a frame fits in a signed displacement")
        })
    }

    pub(super) fn registers(&self) -> impl DoubleEndedIterator<Item = Reg> + '_ {
        self.offsets.keys().copied()
    }
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn own(&mut self, reg: Reg, pointer: Value) {
        if self.cells.contains_key(&reg) {
            return;
        }
        let offset = self.owners.reserve(reg);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), pointer, self.owners.base, offset);
    }

    pub(super) fn take_register(&mut self, reg: Reg) -> Option<Value> {
        let offset = *self.owners.offsets.get(&reg)?;
        let base = self.owners.base;
        let pointer = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), base, offset);
        let empty = self.b.ins().iconst(types::I64, 0);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), empty, base, offset);
        Some(pointer)
    }

    fn shadow(&self, reg: Reg) -> Option<Reg> {
        if !self.compiler.channels {
            return None;
        }
        self.guest().body.shadow_of(reg)
    }

    fn kept(&mut self, reg: Reg) -> Result<Option<Reg>, String> {
        let Some(shadow) = self.shadow(reg) else {
            return Ok(None);
        };
        let Some(ty) = self.typing.before(self.pc, reg).and_then(Type::id) else {
            return Ok(None);
        };
        Ok(self.compiler.may_hold_channel(ty)?.then_some(shadow))
    }

    pub(super) fn reserve_shadows(&mut self) {
        let body = self.guest().body;
        if self.compiler.channels {
            for shadow in body.shadow_start..body.shadow_end {
                self.owners.reserve(shadow);
            }
        }
    }

    // ADR-0209: the last use of a tested binding that can hold a channel leaves its value to its
    // block's cleanup. An empty register leaves what the shadow already keeps.
    pub(super) fn release_binding(&mut self, reg: Reg) -> Result<(), String> {
        let Some(shadow) = self.kept(reg)? else {
            self.release(reg);
            return Ok(());
        };
        if let Some(owner) = self.take(reg) {
            let offset = self.owners.reserve(shadow);
            let base = self.owners.base;
            let earlier = self
                .b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), base, offset);
            let empty = self.b.ins().iconst(types::I64, 0);
            let kept = self.b.ins().select(owner, owner, earlier);
            let replaced = self.b.ins().select(owner, earlier, empty);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), kept, base, offset);
            self.release_pointer(replaced);
        }
        Ok(())
    }

    pub(super) fn forget_shadow(&mut self, reg: Reg) {
        if let Some(shadow) = self.shadow(reg) {
            self.release(shadow);
        }
    }

    pub(super) fn leave(&mut self, results: &[Value]) {
        let args: Vec<_> = results.iter().copied().map(Into::into).collect();
        self.b.ins().jump(self.owners.exit, &args);
    }

    fn each_owner(&mut self, base: Value, bytes: u32, visit: impl FnOnce(&mut Self, Value)) {
        if bytes == 8 {
            visit(self, base);
            return;
        }
        let end = self.b.ins().iadd_imm_s(base, i64::from(bytes));
        let header = self.b.create_block();
        let done = self.b.create_block();
        let slot = self.b.append_block_param(header, types::I64);
        self.b.ins().jump(header, &[base.into()]);
        self.b.switch_to_block(header);
        visit(self, slot);
        let next = self.b.ins().iadd_imm_s(slot, 8);
        let more = self.b.ins().icmp(IntCC::NotEqual, next, end);
        self.b.ins().brif(more, header, &[next.into()], done, &[]);
        self.b.switch_to_block(done);
    }

    pub(super) fn finish_owners(&mut self) -> Result<(), String> {
        let bytes = u32::try_from(self.owners.offsets.len() * 8)
            .map_err(|_| "native ownership frame is too large")?;
        self.b.switch_to_block(self.owners.init);
        let zero = self.b.ins().iconst(types::I64, 0);
        let base = if bytes == 0 {
            zero
        } else {
            let slot = self.b.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                bytes,
                3,
            ));
            let base = self.b.ins().stack_addr(types::I64, slot, 0);
            self.each_owner(base, bytes, |emit, address| {
                emit.b
                    .ins()
                    .store(MemFlagsData::trusted(), zero, address, 0);
            });
            base
        };
        self.b.ins().jump(self.owners.start, &[base.into()]);

        self.b.switch_to_block(self.owners.exit);
        let results = self.b.block_params(self.owners.exit).to_vec();
        if bytes != 0 {
            self.each_owner(self.owners.base, bytes, |emit, address| {
                let pointer = emit
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), address, 0);
                emit.release_pointer(pointer);
            });
        }
        self.b.ins().store(
            MemFlagsData::trusted(),
            self.caller_depth,
            self.ctx,
            abi::CONTEXT_DEPTH,
        );
        self.release_stack();
        self.b.ins().return_(&results);
        Ok(())
    }
}
