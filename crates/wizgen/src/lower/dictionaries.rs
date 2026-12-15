use std::mem::size_of;

use cranelift::module::{DataDescription, DataId, FuncId, Module};
use cranelift::prelude::{InstBuilder, types};
use wizir::code::{Reg, Type};

use super::Compiler;
use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn dictionary(
        &mut self,
        dst: Reg,
        conformance: u32,
        start: Reg,
        count: u32,
    ) -> Result<(), String> {
        let declaration = self
            .compiler
            .program
            .conformances
            .get(conformance as usize)
            .ok_or("dictionary names no conformance")?;
        if declaration.interface.is_none() || declaration.witnesses.len() != count as usize {
            return Err("dictionary has the wrong number of witnesses".to_owned());
        }
        let slot = *self
            .compiler
            .program
            .conformance_slots
            .get(conformance as usize)
            .ok_or("dictionary has no conformance slot")?;
        let ty = self
            .typing
            .result(self.pc)
            .and_then(Type::id)
            .ok_or("dictionary has no result type")?;
        let layout = self.compiler.layouts.dictionary(ty, count)?;
        let row = self.compiler.layouts.layout(layout);
        let bytes = row.object_size;
        let offsets = row.counted.clone();
        if offsets.len() != count as usize {
            return Err("dictionary layout has the wrong witness count".to_owned());
        }
        let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let bytes = self.b.ins().iconst(types::I64, i64::from(bytes));
        let call = self
            .b
            .ins()
            .call(self.runtime.alloc, &[self.ctx, id, bytes]);
        let dictionary = self.b.inst_results(call)[0];
        self.allocated(dictionary);
        let slot = self.b.ins().iconst(types::I64, i64::from(slot));
        self.b.ins().store(
            cranelift::codegen::ir::MemFlagsData::trusted(),
            slot,
            dictionary,
            wizexec::compiled::abi::DICTIONARY_SLOT,
        );
        for (index, offset) in offsets.into_iter().enumerate() {
            let reg = start + index as u32;
            let witness = self.single(reg)?;
            let offset =
                i32::try_from(offset).map_err(|_| "dictionary witness offset exceeds i32")?;
            self.b.ins().store(
                cranelift::codegen::ir::MemFlagsData::trusted(),
                witness,
                dictionary,
                offset,
            );
            self.take(reg);
        }
        self.write(dst, &[dictionary])
    }
}

impl<M: Module> Compiler<'_, M> {
    pub(super) fn dispatch_table(&mut self, arms: &[FuncId]) -> Result<DataId, String> {
        if size_of::<usize>() != 8 || self.module.target_config().pointer_type() != types::I64 {
            return Err("native dispatch table needs 64-bit pointers".to_owned());
        }
        let bytes = arms
            .len()
            .checked_mul(size_of::<usize>())
            .ok_or("native dispatch table exceeds address space")?;
        u32::try_from(bytes).map_err(|_| "native dispatch table exceeds 4 GiB")?;
        let mut description = DataDescription::new();
        description.define(vec![0; bytes.max(size_of::<usize>())].into_boxed_slice());
        description.set_align(size_of::<usize>() as u64);
        for (index, &function) in arms.iter().enumerate() {
            let offset = (index * size_of::<usize>()) as u32;
            let reference = self.module.declare_func_in_data(function, &mut description);
            description.write_function_addr(offset, reference);
        }
        let data = self
            .module
            .declare_anonymous_data(false, false)
            .map_err(|error| error.to_string())?;
        self.module
            .define_data(data, &description)
            .map_err(|error| error.to_string())?;
        Ok(data)
    }
}
