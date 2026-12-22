use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizir::builtin::Builtin as B;
use wizir::code::{Reg, Type};

use super::body::Emit;
use super::layouts::Form;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn channel(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        match kind {
            B::ChanNew => {
                let layout = self.result_layout()?;
                if !matches!(
                    self.compiler.layouts.layout(layout).form,
                    Form::Channel { .. }
                ) {
                    return Err("channel constructor needs a channel result".to_owned());
                }
                let capacity = self.single(start)?;
                let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.channel_open, &[self.ctx, id, capacity]);
                let channel = self.b.inst_results(call)[0];
                self.allocated(channel);
                self.write(dst, &[channel])
            }
            B::ChanSend => {
                let channel = self.single(start)?;
                let layout = self.read_layout(start)?;
                let Form::Channel { element } = self.compiler.layouts.layout(layout).form else {
                    return Err("send needs a channel".to_owned());
                };
                let option = self
                    .compiler
                    .layouts
                    .option(&self.compiler.program.world, element)?;
                let element_layout = self.compiler.layout(element)?;
                let (packet, payload) = self.some_storage(option)?;
                let values = self.read(start + 1)?;
                let counted = self.counted_layout(element_layout);
                let lent = matches!(self.typing.before(self.pc, start + 1), Some(Type::Lent(_)));
                if counted && lent {
                    self.retain(values[0]);
                }
                self.store_element(payload, element_layout, &values)?;
                let slot = self.b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    1,
                    0,
                ));
                let out = self.b.ins().stack_addr(types::I64, slot, 0);
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.channel_send, &[self.ctx, channel, packet, out]);
                let status = self.b.inst_results(call)[0];
                let transferred = self
                    .b
                    .ins()
                    .load(types::I8, MemFlagsData::trusted(), out, 0);
                let sent = self.b.create_block();
                let rejected = self.b.create_block();
                let done = self.b.create_block();
                self.b.ins().brif(transferred, sent, &[], rejected, &[]);
                self.b.switch_to_block(sent);
                if counted && !lent {
                    self.take(start + 1);
                }
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(rejected);
                self.b.set_cold_block(rejected);
                if counted && !lent {
                    let empty = self.b.ins().iconst(types::I64, 0);
                    self.b
                        .ins()
                        .store(MemFlagsData::trusted(), empty, payload, 0);
                }
                self.release_pointer(packet);
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(done);
                self.channel_status(status);
                self.write(dst, &[])
            }
            B::ChanReceive => {
                let channel = self.single(start)?;
                let option = self.result_layout()?;
                let slot = self.b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let out = self.b.ins().stack_addr(types::I64, slot, 0);
                let layout = self.b.ins().iconst(types::I32, i64::from(option.0));
                let call = self.b.ins().call(
                    self.runtime.channel_receive,
                    &[self.ctx, channel, layout, out],
                );
                let status = self.b.inst_results(call)[0];
                self.channel_status(status);
                let packet = self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), out, 0);
                let received = self.b.create_block();
                let closed = self.b.create_block();
                let done = self.b.create_block();
                self.b.append_block_param(done, types::I64);
                self.b.ins().brif(packet, received, &[], closed, &[]);
                self.b.switch_to_block(received);
                self.b.ins().jump(done, &[packet.into()]);
                self.b.switch_to_block(closed);
                let none = self.static_value(option, super::Static::Variant(1))?;
                self.b.ins().jump(done, &[none.into()]);
                self.b.switch_to_block(done);
                let value = self.b.block_params(done)[0];
                self.write(dst, &[value])
            }
            B::ChanClose => {
                let channel = self.single(start)?;
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.channel_close, &[self.ctx, channel]);
                let status = self.b.inst_results(call)[0];
                self.channel_status(status);
                self.write(dst, &[])
            }
            _ => Err(format!("unsupported native channel builtin {kind:?}")),
        }
    }

    fn channel_status(&mut self, status: Value) {
        let failed = self.b.create_block();
        let ready = self.b.create_block();
        self.b.ins().brif(status, failed, &[], ready, &[]);
        self.b.switch_to_block(failed);
        self.b.set_cold_block(failed);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.propagate();
        self.b.switch_to_block(ready);
    }
}
