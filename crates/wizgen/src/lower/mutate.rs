use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::builtin::Builtin as B;
use wizir::code::{Reg, Type};

use super::body::Emit;
use super::layouts::Form;
use super::places::Target;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn builtin(
        &mut self,
        dst: Reg,
        kind: B,
        start: Reg,
        count: u32,
        writes: u32,
    ) -> Result<(), String> {
        self.checkpoint(true);
        let writes = &self.compiler.program.writebacks[writes as usize];
        match (kind, writes.as_slice()) {
            (B::ListNew | B::BytesNew, []) => self.list(dst, start, 0)?,
            (B::ListLen | B::BytesLen, []) => self.iter_len(dst, start)?,
            (B::ListGet | B::BytesGet, []) => {
                let sequence = self.sequence(start)?;
                let layout = self.read_layout(start)?;
                let index = self.single(start + 1)?;
                self.lookup(dst, sequence, layout, index, None)?;
            }
            (B::ListPush | B::BytesPush | B::ListPop, [receiver]) if receiver.param == 0 => {
                let target = self.project(receiver.source.place, true)?;
                let values = self.load_target(target)?;
                let pop = kind == B::ListPop;
                let sequence = self.reserve(target, &values, u32::from(!pop))?;
                if pop {
                    let index = self.b.ins().iadd_imm_s(sequence[2], -1);
                    self.lookup(dst, sequence, target.layout, index, Some(target))?;
                } else {
                    self.push(target, sequence, start + 1)?;
                    self.write(dst, &[])?;
                }
            }
            (_, []) => self.text_builtin(dst, kind, start, count)?,
            _ => return Err(format!("unsupported native mutation {kind:?}")),
        }
        for i in 0..count {
            if start + i != dst && !writes.iter().any(|write| write.param == i) {
                self.release(start + i);
            }
        }
        Ok(())
    }

    pub(super) fn reserve(
        &mut self,
        target: Target,
        sequence: &[Value],
        additional: u32,
    ) -> Result<[Value; 3], String> {
        let &[buffer, start, len] = sequence else {
            return Err("reserve needs a sequence".to_owned());
        };
        let mut load = |offset| {
            self.b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), buffer, offset)
        };
        let count = load(abi::HEADER_COUNT);
        let used = load(abi::BUFFER_LEN);
        let capacity = load(abi::BUFFER_CAPACITY);
        let unique = self.b.ins().icmp_imm_s(IntCC::Equal, count, 1);
        let full = self.b.ins().icmp(IntCC::Equal, used, len);
        let exclusive = self.b.ins().band(unique, full);
        let spare = self.b.ins().isub(capacity, len);
        let fits = self.b.ins().icmp_imm_s(
            IntCC::UnsignedGreaterThanOrEqual,
            spare,
            i64::from(additional),
        );
        let ready = self.b.ins().band(exclusive, fits);
        let slow = self.b.create_block();
        let done = self.b.create_block();
        self.b.append_block_param(done, types::I64);
        self.b.ins().brif(ready, done, &[buffer.into()], slow, &[]);
        self.b.switch_to_block(slow);
        self.b.set_cold_block(slow);
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<abi::Sequence>() as u32,
            3,
        ));
        let window = self.b.ins().stack_addr(types::I64, slot, 0);
        for (value, offset) in [
            (buffer, abi::SEQUENCE_BUFFER),
            (start, abi::SEQUENCE_START),
            (len, abi::SEQUENCE_LEN),
        ] {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, window, offset);
        }
        let id = self.b.ins().iconst(types::I32, i64::from(target.layout.0));
        let extra = self.b.ins().iconst(types::I64, i64::from(additional));
        let call = self
            .b
            .ins()
            .call(self.runtime.reserve, &[self.ctx, window, id, extra]);
        let status = self.b.inst_results(call)[0];
        let failed = self.b.create_block();
        let reserved = self.b.create_block();
        self.b.ins().brif(status, failed, &[], reserved, &[]);
        self.b.switch_to_block(failed);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.propagate();
        self.b.switch_to_block(reserved);
        let fresh = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            window,
            abi::SEQUENCE_BUFFER,
        );
        self.b.ins().jump(done, &[fresh.into()]);
        self.b.switch_to_block(done);
        let fresh = self.b.block_params(done)[0];
        let zero = self.b.ins().iconst(types::I64, 0);
        let sequence = [fresh, zero, len];
        self.store_target(target, &sequence)?;
        Ok(sequence)
    }

    fn element_layout(&mut self, layout: LayoutId) -> Result<LayoutId, String> {
        let Form::Sequence { element } = self.compiler.layouts.layout(layout).form else {
            return Err("expected a native sequence".to_owned());
        };
        self.compiler.layout(element)
    }

    fn resize(
        &mut self,
        target: Target,
        [buffer, start, _]: [Value; 3],
        len: Value,
    ) -> Result<(), String> {
        self.b
            .ins()
            .store(MemFlagsData::trusted(), len, buffer, abi::BUFFER_LEN);
        self.store_target(target, &[buffer, start, len])
    }

    fn push(&mut self, target: Target, sequence: [Value; 3], reg: Reg) -> Result<(), String> {
        let element = self.element_layout(target.layout)?;
        let address = self.unchecked_element(&sequence, element, sequence[2])?;
        let values = self.read(reg)?;
        if self.counted_layout(element) {
            if matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_))) {
                self.retain(values[0]);
            } else {
                self.take(reg);
            }
        }
        self.store_element(address, element, &values)?;
        let len = self.b.ins().iadd_imm_s(sequence[2], 1);
        self.resize(target, sequence, len)
    }

    fn lookup(
        &mut self,
        dst: Reg,
        sequence: [Value; 3],
        layout: LayoutId,
        index: Value,
        pop: Option<Target>,
    ) -> Result<(), String> {
        let element = self.element_layout(layout)?;
        let option = self.result_layout()?;
        let some = &self.compiler.layouts.layout(option).variants[0];
        let (size, offset) = (some.size, some.fields[0].offset);
        let found = self.b.create_block();
        let missing = self.b.create_block();
        let done = self.b.create_block();
        self.b.append_block_param(done, types::I64);
        let inside = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThan, index, sequence[2]);
        self.b.ins().brif(inside, found, &[], missing, &[]);
        self.b.switch_to_block(missing);
        let none = self.static_value(option, super::Static::Variant(1))?;
        self.b.ins().jump(done, &[none.into()]);
        self.b.switch_to_block(found);
        let id = self.b.ins().iconst(types::I32, i64::from(option.0));
        let size = self.b.ins().iconst(types::I64, i64::from(size));
        let call = self.b.ins().call(self.runtime.alloc, &[self.ctx, id, size]);
        let some = self.b.inst_results(call)[0];
        self.allocated(some);
        let address = self.unchecked_element(&sequence, element, index)?;
        let values = self.load_element(address, element);
        if let Some(target) = pop {
            self.resize(target, sequence, index)?;
        } else if self.counted_layout(element) {
            self.retain(values[0]);
        }
        let payload = self.b.ins().iadd_imm_s(some, i64::from(offset));
        self.store_element(payload, element, &values)?;
        self.b.ins().jump(done, &[some.into()]);
        self.b.switch_to_block(done);
        let result = self.b.block_params(done)[0];
        self.write(dst, &[result])
    }
}
