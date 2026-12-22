use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Mode, Operand, Reg, Root};

use super::body::Emit;
use super::layouts::Form;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn full_buffer(&mut self, dst: Reg, buffer: Value) -> Result<(), String> {
        let zero = self.b.ins().iconst(types::I64, 0);
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), buffer, abi::BUFFER_LEN);
        self.write(dst, &[buffer, zero, len])
    }

    pub(super) fn list(&mut self, dst: Reg, start: Reg, count: u32) -> Result<(), String> {
        let layout = self.result_layout()?;
        let Form::Sequence { element } = self.compiler.layouts.layout(layout).form else {
            return Err("native list result is not a sequence".to_owned());
        };
        let zero = self.b.ins().iconst(types::I64, 0);
        if count == 0 {
            let buffer = self.empty_buffer(layout)?;
            return self.write(dst, &[buffer, zero, zero]);
        }

        let element = self.compiler.layout(element)?;
        let stride = u64::from(self.compiler.layouts.layout(element).value_size);
        let bytes = u64::try_from(abi::BUFFER_ELEMENTS)
            .ok()
            .and_then(|header| {
                stride
                    .checked_mul(u64::from(count))
                    .and_then(|data| header.checked_add(data))
            })
            .ok_or("native list allocation exceeds u64")?;
        let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let bytes = self.b.ins().iconst(types::I64, bytes as i64);
        let call = self
            .b
            .ins()
            .call(self.runtime.alloc, &[self.ctx, id, bytes]);
        let buffer = self.b.inst_results(call)[0];
        self.allocated(buffer);

        let count_value = self.b.ins().iconst(types::I64, i64::from(count));
        self.b
            .ins()
            .store(MemFlagsData::trusted(), zero, buffer, abi::BUFFER_LEN);
        self.b.ins().store(
            MemFlagsData::trusted(),
            count_value,
            buffer,
            abi::BUFFER_CAPACITY,
        );
        for index in 0..count {
            let at = self.b.ins().iconst(types::I64, i64::from(index));
            let address = self.unchecked_element(&[buffer, zero, count_value], element, at)?;
            let reg = start
                .checked_add(index)
                .ok_or("native list register range overflows")?;
            let values = self.read(reg)?;
            self.store_element(address, element, &values)?;
            if self.counted_layout(element) {
                self.take(reg);
            }
        }
        self.b.ins().store(
            MemFlagsData::trusted(),
            count_value,
            buffer,
            abi::BUFFER_LEN,
        );
        self.write(dst, &[buffer, zero, count_value])
    }

    pub(super) fn iter_len(&mut self, dst: Reg, source: Reg) -> Result<(), String> {
        let layout = self.read_layout(source)?;
        if matches!(self.compiler.layouts.layout(layout).form, Form::Store(_)) {
            let store = self.single(source)?;
            let length =
                self.b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), store, abi::STORE_USED);
            return self.write(dst, &[length]);
        }
        let sequence = self.sequence(source)?;
        self.write(dst, &[sequence[2]])
    }

    pub(super) fn iter_elem(
        &mut self,
        dst: Reg,
        source: Operand,
        index: Reg,
    ) -> Result<(), String> {
        let Root::Local(source_reg) = source.place.root else {
            return Err("native iteration needs a local sequence".to_owned());
        };
        if !source.has_empty_path() || source.mode == Mode::Borrow {
            return Err("native iteration needs a local sequence value".to_owned());
        }
        let layout = self.read_layout(source_reg)?;
        if let Form::Store(kind) = self.compiler.layouts.layout(layout).form {
            return self.store_iter_elem(dst, source_reg, source.mode, index, kind);
        }
        let mut sequence = self.sequence(source_reg)?;
        let Form::Sequence { element } = self.compiler.layouts.layout(layout).form else {
            return Err("native iteration source is not a sequence".to_owned());
        };
        let element = self.compiler.layout(element)?;
        if source.mode == Mode::Move && self.counted_layout(element) {
            let target = self.project(source.place, true)?;
            sequence = self.reserve(target, &sequence, 0)?;
        }
        let index = self.single(index)?;
        let outside =
            self.b
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, index, sequence[2]);
        self.trap_if(outside, abi::TrapKind::InvalidIterator);
        let address = self.unchecked_element(&sequence, element, index)?;
        let values = self.load_element(address, element);
        if self.counted_layout(element) {
            match source.mode {
                Mode::Copy => self.retain(values[0]),
                Mode::Move => {
                    let empty = self.b.ins().iconst(types::I64, 0);
                    self.b
                        .ins()
                        .store(MemFlagsData::trusted(), empty, address, 0);
                }
                Mode::Borrow => unreachable!("borrowed iteration was refused above"),
            }
        }
        self.write(dst, &values)
    }

    pub(super) fn element_address(
        &mut self,
        sequence: &[Value],
        element: LayoutId,
        index: Value,
    ) -> Result<Value, String> {
        let [_, _, len] = sequence else {
            return Err("native sequence needs buffer, start and length".to_owned());
        };
        self.check_index(index, *len);
        self.unchecked_element(sequence, element, index)
    }

    pub(super) fn unchecked_element(
        &mut self,
        sequence: &[Value],
        element: LayoutId,
        index: Value,
    ) -> Result<Value, String> {
        let [buffer, start, _] = sequence else {
            return Err("native sequence needs buffer, start and length".to_owned());
        };
        let stride = i64::from(self.compiler.layouts.layout(element).value_size);
        let index = self.b.ins().iadd(*start, index);
        let offset = self.b.ins().imul_imm_s(index, stride);
        let first = self
            .b
            .ins()
            .iadd_imm_s(*buffer, i64::from(abi::BUFFER_ELEMENTS));
        Ok(self.b.ins().iadd(first, offset))
    }

    pub(super) fn sequence(&mut self, reg: Reg) -> Result<[Value; 3], String> {
        self.read(reg)?.try_into().map_err(|values: Vec<Value>| {
            format!("register {reg} is not a sequence ({} words)", values.len())
        })
    }

    pub(super) fn counted_layout(&self, layout: LayoutId) -> bool {
        !matches!(self.compiler.layouts.layout(layout).form, Form::Scalar(_))
    }

    pub(super) fn load_element(&mut self, address: Value, layout: LayoutId) -> Vec<Value> {
        component_offsets(self.compiler.layouts.layout(layout))
            .into_iter()
            .map(|(offset, ty)| {
                self.b
                    .ins()
                    .load(ty, MemFlagsData::trusted(), address, offset)
            })
            .collect()
    }

    pub(super) fn store_element(
        &mut self,
        address: Value,
        layout: LayoutId,
        values: &[Value],
    ) -> Result<(), String> {
        let parts = component_offsets(self.compiler.layouts.layout(layout));
        if parts.len() != values.len() {
            return Err("native sequence element has the wrong machine width".to_owned());
        }
        for ((offset, _), &value) in parts.into_iter().zip(values) {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, address, offset);
        }
        Ok(())
    }
}

fn component_offsets(layout: &super::layouts::Layout) -> Vec<(i32, cranelift::prelude::Type)> {
    let mut offset = 0_i32;
    parts(layout)
        .into_iter()
        .map(|ty| {
            let field = (offset, ty);
            offset += i32::try_from(ty.bytes()).expect("machine value width fits i32");
            field
        })
        .collect()
}
