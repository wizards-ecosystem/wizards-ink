use cranelift::codegen::ir::{StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizexec::compiled::abi::LayoutId;
use wizir::code::{Body, Reg};

use super::body::Emit;
use super::layouts::Form;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn compatible(&self, source: LayoutId, target: LayoutId) -> bool {
        let layouts = &self.compiler.layouts;
        let from = layouts.layout(source);
        let to = layouts.layout(target);
        layouts.types().within(from.ty, to.ty)
            || matches!(
                (from.form, to.form),
                (Form::Dictionary, Form::Dictionary) | (Form::Erased, Form::Erased)
            )
    }

    fn inline_slot(&mut self, layout: LayoutId) -> Value {
        let size = self.compiler.layouts.layout(layout).value_size.max(1);
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        self.b.ins().stack_addr(types::I64, slot, 0)
    }

    pub(super) fn adapt(
        &mut self,
        source: LayoutId,
        input: &[Value],
        target: LayoutId,
        on_failure: impl FnOnce(&mut Self),
    ) -> Result<Vec<Value>, String> {
        let world = &self.compiler.program.world;
        self.compiler.layouts.prepare_bridge(world, source)?;
        self.compiler.layouts.prepare_bridge(world, target)?;
        let src = self.inline_slot(source);
        let dst = self.inline_slot(target);
        self.store_element(src, source, input)?;
        let [from, to] =
            [source, target].map(|id| self.b.ins().iconst(types::I32, i64::from(id.0)));
        let call = self
            .b
            .ins()
            .call(self.runtime.adapt, &[self.ctx, from, src, to, dst]);
        let status = self.b.inst_results(call)[0];
        let failed = self.b.create_block();
        let ready = self.b.create_block();
        self.b.ins().brif(status, failed, &[], ready, &[]);
        self.b.switch_to_block(failed);
        self.b.set_cold_block(failed);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        on_failure(self);
        self.b.switch_to_block(ready);
        Ok(self.load_element(dst, target))
    }

    pub(super) fn prepare_arguments(
        &mut self,
        callee: &Body,
        start: Reg,
        updates: &[super::writebacks::Update],
    ) -> Result<Vec<Option<Vec<Value>>>, String> {
        let mut converted = Vec::with_capacity(callee.params.len());
        let mut held = Vec::new();
        for i in 0..callee.params.len() {
            let reg = start + i as Reg;
            let update = updates.iter().find(|u| u.param == i as Reg);
            let source = match update {
                Some(u) => u.target.layout,
                None => self.read_layout(reg)?,
            };
            let target = self
                .compiler
                .layout(callee.entry[i].id().ok_or("untyped call parameter")?)?;
            if self.compatible(source, target) {
                converted.push(None);
                continue;
            }
            let input = match update {
                Some(u) => self.load_target(u.target)?,
                None => self.read(reg)?,
            };
            let values = self.adapt(source, &input, target, |emit| {
                for &pointer in held.iter().rev() {
                    emit.release_pointer(pointer);
                }
                emit.propagate();
            })?;
            if self.counted_layout(target) {
                held.push(values[0]);
            }
            converted.push(Some(values));
        }
        Ok(converted)
    }
}
