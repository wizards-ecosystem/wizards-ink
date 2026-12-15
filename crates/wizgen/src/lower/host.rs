use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, types};
use std::mem::offset_of;
use wizexec::compiled::abi;
use wizexec::compiled::bridge::{Arguments, Operation};
use wizir::builtin::Builtin as B;
use wizir::code::Reg;

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn host_output(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Arguments>() as u32,
            3,
        ));
        let args = self.b.ins().stack_addr(types::I64, slot, 0);
        let span = self.body.spans[self.pc];
        for (at, value) in [
            (offset_of!(Arguments, module), self.body.module.0),
            (offset_of!(Arguments, start), span.start),
            (offset_of!(Arguments, end), span.end),
        ] {
            let word = self.b.ins().iconst(types::I32, i64::from(value));
            self.b
                .ins()
                .store(MemFlagsData::trusted(), word, args, at as i32);
        }
        let zero = self.b.ins().iconst(types::I64, 0);
        let (operation, bytes, len) = match kind {
            B::IoFlush => (Operation::Flush, args, zero),
            B::IoWriteBytes => {
                let [buffer, from, len] = self.sequence(start)?;
                let base = self
                    .b
                    .ins()
                    .iadd_imm_s(buffer, i64::from(abi::BUFFER_ELEMENTS));
                (Operation::Write, self.b.ins().iadd(base, from), len)
            }
            B::Print | B::IoEprint | B::IoWrite => {
                let operation = match kind {
                    B::Print => Operation::Print,
                    B::IoEprint => Operation::Error,
                    _ => Operation::Write,
                };
                let text = self.single(start)?;
                let len =
                    self.b
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), text, abi::TEXT_LEN);
                let bytes = self.b.ins().iadd_imm_s(text, i64::from(abi::TEXT_BYTES));
                (operation, bytes, len)
            }
            _ => unreachable!("a standard output operation"),
        };
        self.b.ins().store(
            MemFlagsData::trusted(),
            bytes,
            args,
            offset_of!(Arguments, data) as i32,
        );
        self.b.ins().store(
            MemFlagsData::trusted(),
            len,
            args,
            offset_of!(Arguments, len) as i32,
        );
        let op = self.b.ins().iconst(types::I32, operation as i64);
        let site = self.site();
        let call = self
            .b
            .ins()
            .call(self.runtime.host, &[self.ctx, op, args, zero, site]);
        let status = self.b.inst_results(call)[0];
        let done = self.b.create_block();
        let failed = self.plan(self.body.unwind[self.pc]);
        self.b.ins().brif(status, failed, &[], done, &[]);
        self.b.switch_to_block(done);
        self.write(dst, &[])
    }
}
