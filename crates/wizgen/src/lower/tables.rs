use super::body::Emit;
use super::places::{Location, Target};
use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::{
    abi::{self, LayoutId},
    layouts::Kind,
    stores::{FAILED, MISSING, Probe},
};
use wizir::builtin::Builtin as B;
use wizir::code::{Mode, Reg, Writeback};

impl<M: Module> Emit<'_, '_, '_, M> {
    fn new_store(&mut self, layout: LayoutId, minimum: u32) -> Value {
        let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let size = self.b.ins().iconst(types::I64, i64::from(minimum));
        let call = self
            .b
            .ins()
            .call(self.runtime.store_new, &[self.ctx, id, size]);
        let store = self.b.inst_results(call)[0];
        self.allocated(store);
        store
    }

    pub(super) fn unique_store(&mut self, target: Target, grow: bool) -> Result<Value, String> {
        let [store] = self.load_target(target)?[..] else {
            return Err("expected store pointer".to_owned());
        };
        let function = if grow {
            self.runtime.store_reserve
        } else {
            self.runtime.separate
        };
        let call = self.b.ins().call(function, &[self.ctx, store]);
        let unique = self.b.inst_results(call)[0];
        self.allocated(unique);
        self.store_target(target, &[unique])?;
        Ok(unique)
    }

    fn probe(
        &mut self,
        target: Option<Target>,
        store: Value,
        key: Reg,
        mode: Probe,
    ) -> Result<(Value, Value), String> {
        let slot =
            self.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let cell = self.b.ins().stack_addr(types::I64, slot, 0);
        self.b.ins().store(MemFlagsData::trusted(), store, cell, 0);
        let address = self.borrowed(key)?;
        let pending = mode == Probe::Literal;
        let mode = self.b.ins().iconst(types::I32, mode as i64);
        let site = self.site();
        let call = self.b.ins().call(
            self.runtime.store_probe,
            &[self.ctx, cell, address, mode, site],
        );
        let index = self.b.inst_results(call)[0];
        let failed = self.b.ins().icmp_imm_s(IntCC::Equal, index, FAILED);
        if pending {
            let valid = self.b.create_block();
            let failure = self.b.create_block();
            self.b.ins().brif(failed, failure, &[], valid, &[]);
            self.b.switch_to_block(failure);
            self.b.set_cold_block(failure);
            self.abandon_returned(store);
            self.propagate();
            self.b.switch_to_block(valid);
        } else {
            self.failed_if(failed);
        }
        let store = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), cell, 0);
        if let Some(target) = target {
            self.store_target(target, &[store])?;
        }
        Ok((store, index))
    }

    fn store_row(&mut self, store: Value, index: Value) -> Value {
        let site = self.site();
        let call = self
            .b
            .ins()
            .call(self.runtime.store_at, &[self.ctx, store, index, site]);
        let row = self.b.inst_results(call)[0];
        let failed = self.b.ins().icmp_imm_s(IntCC::Equal, row, 0);
        self.failed_if(failed);
        row
    }

    fn row_slot(&mut self, layout: LayoutId, row: Value, column: usize) -> Result<Target, String> {
        let field = self.compiler.layouts.layout(layout).fields[column];
        let slot = self.b.ins().iadd_imm_s(row, i64::from(field.offset));
        Ok(Target {
            layout: self.compiler.layout(field.ty)?,
            location: Location::Memory(slot),
            window: None,
        })
    }

    fn install_key(&mut self, layout: LayoutId, row: Value, key: Reg) -> Result<(), String> {
        let slot = self.row_slot(layout, row, 0)?;
        let values = self.read(key)?;
        if self.counted_layout(slot.layout) {
            let old = self.load_target(slot)?;
            self.retain(values[0]);
            self.release_pointer(old[0]);
        }
        self.store_target(slot, &values)
    }

    pub(super) fn map_target(
        &mut self,
        target: Target,
        key: Reg,
        mode: Probe,
    ) -> Result<Target, String> {
        let initial = self.load_target(target)?[0];
        let exclusive = matches!(mode, Probe::Put | Probe::Mutate);
        let (store, index) = self.probe(exclusive.then_some(target), initial, key, mode)?;
        if mode == Probe::Read {
            let missing = self.b.ins().icmp_imm_s(IntCC::Equal, index, MISSING);
            self.trap_if(missing, abi::TrapKind::InvalidVariant);
        }
        let row = self.store_row(store, index);
        if exclusive {
            self.install_key(target.layout, row, key)?;
        }
        self.row_slot(target.layout, row, 1)
    }

    pub(super) fn map_literal(
        &mut self,
        dst: Reg,
        start: Reg,
        pairs: u32,
        cleanup: bool,
    ) -> Result<(), String> {
        let layout = self.result_layout()?;
        let store = self.new_store(layout, pairs);
        for i in 0..pairs {
            let key = start + 2 * i;
            let value = key + 1;
            let (_, index) = self.probe(None, store, key, Probe::Literal)?;
            let row = self.store_row(store, index);
            self.install_key(layout, row, key)?;
            self.release(key);
            let slot = self.row_slot(layout, row, 1)?;
            let incoming = self.read(value)?;
            if self.counted_layout(slot.layout) {
                let old = self.load_target(slot)?[0];
                self.take(value);
                if cleanup {
                    self.own(value, old);
                } else {
                    self.release_pointer(old);
                }
            }
            self.store_target(slot, &incoming)?;
        }
        if cleanup {
            let mut failed = self.b.ins().iconst(types::I32, 0);
            for i in (0..pairs).rev() {
                failed = self.abandon(start + 2 * i + 1, self.runtime.cleanup, failed);
            }
            let success = self.b.create_block();
            let discard = self.b.create_block();
            self.b.ins().brif(failed, discard, &[], success, &[]);
            self.b.switch_to_block(discard);
            self.abandon_returned(store);
            let plan = self.plan(
                self.compiler
                    .program
                    .suspended_plan(self.guest().instance.body, self.pc as u32),
            );
            self.b.ins().jump(plan, &[]);
            self.b.switch_to_block(success);
        }
        self.write(dst, &[store])
    }

    fn remove_position(
        &mut self,
        layout: LayoutId,
        store: Value,
        index: Value,
        row: Value,
    ) -> Result<(), String> {
        let key = self.row_slot(layout, row, 0)?;
        if self.counted_layout(key.layout) {
            let key = self.load_target(key)?;
            self.release_pointer(key[0]);
        }
        self.b
            .ins()
            .call(self.runtime.store_erase, &[self.ctx, store, index]);
        Ok(())
    }

    pub(super) fn map_lookup(
        &mut self,
        dst: Reg,
        target: Target,
        key: Reg,
        remove: bool,
    ) -> Result<(), String> {
        let initial = self.load_target(target)?[0];
        let (store, index) = self.probe(
            remove.then_some(target),
            initial,
            key,
            if remove { Probe::Remove } else { Probe::Read },
        )?;
        let present = self.b.ins().icmp_imm_s(IntCC::NotEqual, index, MISSING);
        self.option_if(dst, present, |emit, option| {
            let row = emit.store_row(store, index);
            let value = emit.row_slot(target.layout, row, 1)?;
            let values = emit.load_target(value)?;
            let (some, payload) = emit.some_storage(option)?;
            if remove {
                emit.remove_position(target.layout, store, index, row)?;
            } else if emit.counted_layout(value.layout) {
                emit.retain(values[0]);
            }
            emit.store_element(payload, value.layout, &values)?;
            Ok(some)
        })
    }

    fn pair(
        &mut self,
        layout: LayoutId,
        row: Value,
        tuple: LayoutId,
        moving: bool,
    ) -> Result<Value, String> {
        let product = self.compiler.layouts.layout(tuple);
        let fields = product.fields.clone();
        let bytes = self
            .b
            .ins()
            .iconst(types::I64, i64::from(product.object_size));
        let id = self.b.ins().iconst(types::I32, i64::from(tuple.0));
        let call = self
            .b
            .ins()
            .call(self.runtime.alloc, &[self.ctx, id, bytes]);
        let pointer = self.b.inst_results(call)[0];
        self.allocated(pointer);
        for (column, field) in fields.into_iter().enumerate() {
            let slot = self.row_slot(layout, row, column)?;
            let values = self.load_target(slot)?;
            if field.counted {
                if column == 1 && moving {
                    self.move_out(slot, values[0]);
                } else {
                    self.retain(values[0]);
                }
            }
            let destination = self.b.ins().iadd_imm_s(pointer, i64::from(field.offset));
            self.store_element(destination, slot.layout, &values)?;
        }
        Ok(pointer)
    }

    fn advance(&mut self, store: Value, cursor: Value) -> Value {
        let call = self
            .b
            .ins()
            .call(self.runtime.store_advance, &[store, cursor]);
        self.b.inst_results(call)[0]
    }

    pub(super) fn store_advance(&mut self, dst: Reg, source: Reg) -> Result<(), String> {
        let store = self.single(source)?;
        let cursor = self.single(dst)?;
        let used = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), store, abi::STORE_USED);
        let outside = self.b.ins().icmp(IntCC::UnsignedGreaterThan, cursor, used);
        self.trap_if(outside, abi::TrapKind::InvalidIterator);
        let next = self.advance(store, cursor);
        self.write(dst, &[next])
    }

    pub(super) fn store_iter_elem(
        &mut self,
        dst: Reg,
        source: Reg,
        mode: Mode,
        index: Reg,
        kind: Kind,
    ) -> Result<(), String> {
        let layout = self.read_layout(source)?;
        let moving = mode == Mode::Move && kind != Kind::Set;
        let store = if moving {
            self.unique_store(Target::register(source, layout), false)?
        } else {
            self.single(source)?
        };
        let cursor = self.single(index)?;
        let row = self.store_row(store, cursor);
        if kind == Kind::Map {
            let tuple = self.result_layout()?;
            let pair = self.pair(layout, row, tuple, moving)?;
            return self.write(dst, &[pair]);
        }
        let item = self.row_slot(layout, row, 0)?;
        let values = self.load_target(item)?;
        if self.counted_layout(item.layout) {
            if moving {
                self.move_out(item, values[0]);
            } else {
                self.retain(values[0]);
            }
        }
        self.write(dst, &values)
    }

    fn first_entry(&mut self, dst: Reg, start: Reg) -> Result<(), String> {
        let layout = self.read_layout(start)?;
        let store = self.single(start)?;
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), store, abi::STORE_LEN);
        self.option_if(dst, len, |emit, option| {
            let zero = emit.b.ins().iconst(types::I64, 0);
            let cursor = emit.advance(store, zero);
            let row = emit.store_row(store, cursor);
            let ty = emit.compiler.layouts.layout(option).variant_field(0, 0)?.ty;
            let tuple = emit.compiler.layout(ty)?;
            let pair = emit.pair(layout, row, tuple, false)?;
            let pending = super::body::TEMPORARY;
            emit.own(pending, pair);
            let (some, payload) = emit.some_storage(option)?;
            emit.take(pending);
            emit.store_element(payload, tuple, &[pair])?;
            Ok(some)
        })
    }

    pub(super) fn empty_store(&mut self, dst: Reg) -> Result<(), String> {
        let layout = self.result_layout()?;
        let store = self.new_store(layout, 0);
        self.write(dst, &[store])
    }

    pub(super) fn store_builtin(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        match kind {
            B::MapNew | B::SetNew | B::DequeNew | B::HeapNew => self.empty_store(dst),
            B::MapLen | B::SetLen | B::DequeLen | B::HeapLen => {
                let store = self.single(start)?;
                let len =
                    self.b
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), store, abi::STORE_LEN);
                self.write(dst, &[len])
            }
            B::MapFirst => self.first_entry(dst, start),
            B::MapKeys | B::MapValues => {
                let store = self.single(start)?;
                let layout = self.result_layout()?;
                let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let column = self
                    .b
                    .ins()
                    .iconst(types::I32, i64::from(kind == B::MapValues));
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.column, &[self.ctx, id, store, column]);
                let buffer = self.b.inst_results(call)[0];
                self.allocated(buffer);
                self.full_buffer(dst, buffer)
            }
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                let left = self.single(start)?;
                let right = self.single(start + 1)?;
                let op = match kind {
                    B::SetUnion => 0,
                    B::SetIntersect => 1,
                    _ => 2,
                };
                let op = self.b.ins().iconst(types::I32, op);
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.set_combine, &[self.ctx, left, right, op]);
                let result = self.b.inst_results(call)[0];
                self.allocated(result);
                self.write(dst, &[result])
            }
            B::MapContainsKey | B::SetContains => {
                let store = self.single(start)?;
                let (_, index) = self.probe(None, store, start + 1, Probe::Read)?;
                let present = self.b.ins().icmp_imm_s(IntCC::NotEqual, index, MISSING);
                self.write(dst, &[present])
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn update_table(
        &mut self,
        dst: Reg,
        kind: B,
        start: Reg,
        receiver: &Writeback,
    ) -> Result<(), String> {
        let target = self.project(receiver.source.place, true)?;
        let key = start + 1;
        if kind == B::MapRemove {
            return self.map_lookup(dst, target, key, true);
        }
        let adding = kind == B::SetAdd;
        let store = self.load_target(target)?[0];
        let (store, index) = self.probe(
            Some(target),
            store,
            key,
            if adding { Probe::Add } else { Probe::Remove },
        )?;
        let changed = self.b.ins().icmp_imm_s(IntCC::NotEqual, index, MISSING);
        let update = self.b.create_block();
        let done = self.b.create_block();
        self.b.ins().brif(changed, update, &[], done, &[]);
        self.b.switch_to_block(update);
        let row = self.store_row(store, index);
        if adding {
            self.install_key(target.layout, row, key)?;
        } else {
            self.remove_position(target.layout, store, index, row)?;
        }
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        if adding {
            self.write(dst, &[])
        } else {
            self.write(dst, &[changed])
        }
    }
}
