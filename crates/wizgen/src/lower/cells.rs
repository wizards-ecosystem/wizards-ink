use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizexec::compiled::abi::LayoutId;
use wizir::code::{CaptureStorage, Reg, Root, Type, TypeId};

use super::body::Emit;
use super::places::{Location, Target};

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub(super) object: Value,
    pub(super) address: Value,
    pub(super) layout: LayoutId,
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn fixed_block(&mut self, layout: LayoutId) -> Value {
        let bytes = self.compiler.layouts.layout(layout).object_size;
        let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let size = self.b.ins().iconst(types::I64, i64::from(bytes));
        let call = self.b.ins().call(self.runtime.alloc, &[self.ctx, id, size]);
        self.b.inst_results(call)[0]
    }

    pub(super) fn cell_slot(&mut self, object: Value, ty: TypeId) -> Result<Cell, String> {
        let id = self.compiler.layouts.cell(ty)?;
        let offset = self.compiler.layouts.layout(id).fields[0].offset;
        let address = self.b.ins().iadd_imm_s(object, i64::from(offset));
        Ok(Cell {
            object,
            address,
            layout: self.compiler.layout(ty)?,
        })
    }

    pub(super) fn bind_environment(&mut self) -> Result<(), String> {
        let mut pending: Vec<(Reg, Cell)> = Vec::new();
        for (&reg, &ty) in self
            .guest()
            .body
            .cells
            .iter()
            .zip(&self.guest().body.cell_types)
        {
            let ty = self.compiler.layouts.resolve(self.guest().instance, ty)?;
            let layout = self.compiler.layouts.cell(ty)?;
            let object = self.fixed_block(layout);
            let valid = self.b.create_block();
            let failure = self.b.create_block();
            self.b.ins().brif(object, valid, &[], failure, &[]);
            self.b.switch_to_block(failure);
            self.b.set_cold_block(failure);
            let site = self.site();
            self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
            for (_, cell) in pending.iter().rev() {
                self.release_pointer(cell.object);
            }
            self.entry_failure(true);
            self.b.switch_to_block(valid);
            let cell = self.cell_slot(object, ty)?;
            if self.counted_layout(cell.layout) {
                let zero = self.b.ins().iconst(types::I64, 0);
                self.b
                    .ins()
                    .store(MemFlagsData::trusted(), zero, cell.address, 0);
            }
            pending.push((reg, cell));
        }
        for (reg, cell) in pending {
            if (reg as usize) < self.guest().body.params.len() {
                let ty = self.parameter(reg as usize)?;
                let values = self.read_as(reg, ty.id().ok_or("untyped shared parameter")?)?;
                if self.counted_layout(cell.layout)
                    && matches!(ty, Type::Lent(_))
                    && self.closure.is_none()
                {
                    self.retain(values[0]);
                }
                self.store_element(cell.address, cell.layout, &values)?;
            }
            self.own(reg, cell.object);
            self.cells.insert(reg, cell);
        }
        Ok(())
    }

    pub(super) fn captured_address(&mut self, index: u32) -> Result<Value, String> {
        let closure = self.closure.ok_or("capture outside a closure")?;
        let layout = self
            .compiler
            .layouts
            .environment(self.compiler.program, self.guest().instance)?;
        let offset = self.compiler.layouts.layout(layout).fields[index as usize].offset;
        Ok(self.b.ins().iadd_imm_s(closure, i64::from(offset)))
    }

    pub(super) fn shared(&mut self, root: Root) -> Result<Value, String> {
        match root {
            Root::Local(reg) => self
                .cells
                .get(&reg)
                .map(|cell| cell.object)
                .ok_or_else(|| "shared capture needs a local cell".to_owned()),
            Root::Capture(index) => {
                let address = self.captured_address(index)?;
                Ok(self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), address, 0))
            }
        }
    }

    pub(super) fn borrowed_root(&self, root: Root) -> bool {
        match root {
            Root::Local(reg) => matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_))),
            Root::Capture(index) => {
                let capture = self.guest().body.captures[index as usize];
                capture.storage == CaptureStorage::Snapshot && !capture.ownership.is_linear()
            }
        }
    }

    pub(super) fn root_target(&mut self, root: Root) -> Result<Target, String> {
        match root {
            Root::Local(reg) => Ok(Target::register(reg, self.read_layout(reg)?)),
            Root::Capture(index) => {
                let capture = self.guest().body.captures[index as usize];
                let ty = self
                    .compiler
                    .layouts
                    .resolve(self.guest().instance, capture.ty)?;
                let address = match capture.storage {
                    CaptureStorage::Cell => {
                        let object = self.shared(root)?;
                        self.cell_slot(object, ty)?.address
                    }
                    CaptureStorage::Snapshot => self.captured_address(index)?,
                };
                Ok(Target {
                    location: Location::Memory(address),
                    layout: self.compiler.layout(ty)?,
                    window: None,
                })
            }
        }
    }
}
