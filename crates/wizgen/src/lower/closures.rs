use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, types};
use wizexec::compiled::abi;
use wizir::code::{BodyId, CaptureSrc, Mode, Reg};

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn make_closure(
        &mut self,
        dst: Reg,
        id: BodyId,
        captures: u32,
    ) -> Result<(), String> {
        let program = self.compiler.program;
        let sources = &program.captures[captures as usize];
        let instance = super::Instance {
            body: id,
            ..self.guest().instance
        };
        let layout = self.compiler.layouts.environment(program, instance)?;
        let fields = self.compiler.layouts.layout(layout).fields.clone();
        let target = self.compiler.declare_instance(instance)?;
        let function = self
            .compiler
            .module
            .declare_func_in_func(target, self.b.func);
        let code = self.b.ins().func_addr(types::I64, function);
        let object = self.fixed_block(layout);
        self.allocated(object);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), code, object, abi::CLOSURE_CODE);
        let empty = self.b.ins().iconst(types::I64, 0);
        for field in fields.iter().filter(|field| field.counted) {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), empty, object, field.offset as i32);
        }
        for (&source, field) in sources.iter().zip(&fields) {
            if let CaptureSrc::Boxed(root) = source {
                let layout = self.compiler.layouts.cell(field.ty)?;
                let cell = self.fixed_block(layout);
                let valid = self.b.create_block();
                let failed = self.b.create_block();
                self.b.ins().brif(cell, valid, &[], failed, &[]);
                self.b.switch_to_block(failed);
                self.b.set_cold_block(failed);
                self.release_pointer(object);
                let site = self.site();
                self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
                self.propagate();
                self.b.switch_to_block(valid);
                let target = self.root_target(root)?;
                let values = self.load_target(target)?;
                if self.counted_layout(target.layout) {
                    self.retain(values[0]);
                }
                let slot = self.cell_slot(cell, field.ty)?;
                self.store_element(slot.address, slot.layout, &values)?;
                self.b
                    .ins()
                    .store(MemFlagsData::trusted(), cell, object, field.offset as i32);
            }
        }
        for (&source, field) in sources.iter().zip(&fields) {
            match source {
                CaptureSrc::Boxed(_) => {}
                CaptureSrc::Shared(root) => {
                    let cell = self.shared(root)?;
                    self.retain(cell);
                    self.b
                        .ins()
                        .store(MemFlagsData::trusted(), cell, object, field.offset as i32);
                }
                CaptureSrc::Snapshot(operand) => {
                    let target = self.root_target(operand.place.root)?;
                    let values = self.load_target(target)?;
                    if field.counted {
                        if operand.mode == Mode::Move && !self.borrowed_root(operand.place.root) {
                            self.move_out(target, values[0]);
                        } else {
                            self.retain(values[0]);
                        }
                    }
                    let address = self.b.ins().iadd_imm_s(object, i64::from(field.offset));
                    self.store_element(address, target.layout, &values)?;
                }
            }
        }
        self.write(dst, &[object])
    }
}
