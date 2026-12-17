use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::builtin::Builtin as B;
use wizir::code::{Reg, Type, Writeback};

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn queue_builtin(
        &mut self,
        dst: Reg,
        kind: B,
        start: Reg,
        receiver: Option<&Writeback>,
    ) -> Result<(), String> {
        match kind {
            B::HeapPush | B::DequePushFront | B::DequePushBack => {
                let receiver = receiver.ok_or("queue push needs a receiver writeback")?;
                let target = self.project(receiver.source.place, true)?;
                let value = self.borrowed(start + 1)?;
                let element = self.read_layout(start + 1)?;
                let store = self.unique_store(target, true)?;
                let front = self.front(kind);
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.queue_push,
                    &[self.ctx, store, front, value, site],
                );
                let status = self.b.inst_results(call)[0];
                self.queue_status(status);
                if self.counted_layout(element) {
                    if matches!(self.typing.before(self.pc, start + 1), Some(Type::Lent(_))) {
                        let owner = self.read(start + 1)?[0];
                        self.retain(owner);
                    } else {
                        self.take(start + 1);
                    }
                }
                self.write(dst, &[])
            }
            B::HeapPop | B::DequePopFront | B::DequePopBack => {
                let receiver = receiver.ok_or("queue pop needs a receiver writeback")?;
                let target = self.project(receiver.source.place, true)?;
                let initial = self.load_target(target)?[0];
                let len =
                    self.b
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), initial, abi::STORE_LEN);
                let inside = self.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0);
                let front = self.front(kind);
                self.option_if(dst, inside, |emit, option| {
                    let store = emit.unique_store(target, false)?;
                    let (some, payload) = emit.some_storage(option)?;
                    let site = emit.site();
                    let call = emit.b.ins().call(
                        emit.runtime.queue_pop,
                        &[emit.ctx, store, front, some, payload, site],
                    );
                    let status = emit.b.inst_results(call)[0];
                    emit.queue_status(status);
                    Ok(some)
                })
            }
            B::HeapPeek | B::DequeFront | B::DequeBack => {
                if receiver.is_some() {
                    return Err("queue peek cannot write its receiver".to_owned());
                }
                let store = self.single(start)?;
                let len =
                    self.b
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), store, abi::STORE_LEN);
                let inside = self.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0);
                let front = self.front(kind);
                self.option_if(dst, inside, |emit, option| {
                    let element_ty = emit.compiler.layouts.layout(option).variant_field(0, 0)?.ty;
                    let element = emit.compiler.layout(element_ty)?;
                    let (some, payload) = emit.some_storage(option)?;
                    let call = emit
                        .b
                        .ins()
                        .call(emit.runtime.queue_peek, &[emit.ctx, store, front]);
                    let address = emit.b.inst_results(call)[0];
                    let values = emit.load_element(address, element);
                    if emit.counted_layout(element) {
                        emit.retain(values[0]);
                    }
                    emit.store_element(payload, element, &values)?;
                    Ok(some)
                })
            }
            _ => Err(format!("unsupported native queue builtin {kind:?}")),
        }
    }

    fn front(&mut self, kind: B) -> Value {
        let front = matches!(
            kind,
            B::DequePushFront | B::DequePopFront | B::DequeFront | B::HeapPop | B::HeapPeek
        );
        self.b.ins().iconst(types::I8, i64::from(front))
    }

    fn queue_status(&mut self, status: Value) {
        let valid = self.b.create_block();
        let invalid = self.b.create_block();
        self.b.ins().brif(status, invalid, &[], valid, &[]);
        self.b.switch_to_block(invalid);
        self.propagate();
        self.b.switch_to_block(valid);
    }
}
