use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, Variable, types};
use wizexec::compiled::abi;
use wizir::code::{Place, Proj, Root};

use super::body::Emit;
use super::places::Location;

#[derive(Clone, Copy)]
pub(super) struct Selection {
    buffer: Variable,
    index: Variable,
    descriptor: Option<Variable>,
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn remember_index(
        &mut self,
        place: Place,
        location: Location,
        buffer: Value,
        index: Value,
    ) {
        let selected = *self.selected.entry(place).or_insert_with(|| Selection {
            buffer: self.b.declare_var(types::I64),
            index: self.b.declare_var(types::I64),
            descriptor: match location {
                Location::Register(_) => None,
                Location::Memory(_) => Some(self.b.declare_var(types::I64)),
            },
        });
        self.b.def_var(selected.buffer, buffer);
        self.b.def_var(selected.index, index);
        if let (Some(descriptor), Location::Memory(address)) = (selected.descriptor, location) {
            self.b.def_var(descriptor, address);
        }
    }

    pub(super) fn retire_index(&mut self, place: Place, failed: Value) -> Result<Value, String> {
        let selection = self
            .selected
            .get(&place)
            .copied()
            .ok_or("missing indexed transfer")?;
        let buffer = self.b.use_var(selection.buffer);
        let index = self.b.use_var(selection.index);
        let site = self.site();
        if matches!(
            self.compiler.program.paths[place.path as usize].last(),
            Some(Proj::Key(_))
        ) {
            let call = self
                .b
                .ins()
                .call(self.runtime.retire_key, &[self.ctx, buffer, index, site]);
            let status = self.b.inst_results(call)[0];
            return Ok(self.merge_status(failed, status));
        }
        let call = self
            .b
            .ins()
            .call(self.runtime.retire_index, &[self.ctx, buffer, index, site]);
        let status = self.b.inst_results(call)[0];
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), buffer, abi::BUFFER_LEN);
        if let Some(descriptor) = selection.descriptor {
            let address = self.b.use_var(descriptor);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), len, address, abi::SEQUENCE_LEN);
        } else if let Root::Local(reg) = place.root {
            let zero = self.b.ins().iconst(types::I64, 0);
            self.set(reg, &[buffer, zero, len]);
        } else {
            return Err("missing capture descriptor for an indexed transfer".to_owned());
        }
        Ok(self.merge_status(failed, status))
    }
}
