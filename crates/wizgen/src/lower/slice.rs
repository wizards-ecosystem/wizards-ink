use std::collections::HashSet;

use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{Block, InstBuilder, Value, types};
use wizexec::compiled::abi;
use wizir::code::TypeId;

use super::body::Emit;
use super::layouts::Form;
use super::places::{Target, Window};

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn slice_needs_copy(&mut self, element: TypeId) -> Result<bool, String> {
        let mut observable = false;
        let mut seen = HashSet::new();
        let mut pending = vec![element];
        while let Some(ty) = pending.pop() {
            if !seen.insert(ty) {
                continue;
            }
            let id = self.compiler.layout(ty)?;
            let layout = self.compiler.layouts.layout(id);
            match layout.form {
                Form::Struct { declaration }
                    if self.compiler.program.world.structs[declaration.0 as usize]
                        .close
                        .is_some() =>
                {
                    return Err("a list with resource elements cannot be sliced".to_owned());
                }
                Form::Sequence { element } => pending.push(element),
                Form::Channel { .. } | Form::Task { .. } | Form::Callable | Form::Erased => {
                    observable = true;
                }
                Form::Scalar(_)
                | Form::Text
                | Form::Struct { .. }
                | Form::Bridge
                | Form::Environment
                | Form::Handle { .. }
                | Form::Fault
                | Form::Cell
                | Form::Dictionary
                | Form::Boxed
                | Form::Store(_)
                | Form::Tuple
                | Form::Enum { .. } => {}
            }
            pending.extend(layout.fields.iter().map(|field| field.ty));
            pending.extend(
                layout
                    .variants
                    .iter()
                    .flatten()
                    .flat_map(|variant| variant.fields.iter().map(|field| field.ty)),
            );
        }
        Ok(observable && self.compiler.channels)
    }

    pub(super) fn sequence_slot(&mut self, [buffer, start, len]: [Value; 3]) -> Value {
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<abi::Sequence>() as u32,
            3,
        ));
        let address = self.b.ins().stack_addr(types::I64, slot, 0);
        for (value, offset) in [
            (buffer, abi::SEQUENCE_BUFFER),
            (start, abi::SEQUENCE_START),
            (len, abi::SEQUENCE_LEN),
        ] {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, address, offset);
        }
        address
    }

    pub(super) fn splice(
        &mut self,
        backing: Target,
        window: Window,
        segment: &[Value],
        failed: Block,
    ) -> Result<(), String> {
        let source = self.load_target(backing)?;
        let destination =
            self.sequence_slot(source.try_into().map_err(|_| "slice needs a sequence")?);
        let replacement = self.sequence_slot(
            segment
                .try_into()
                .map_err(|_| "slice replacement needs a sequence")?,
        );
        self.retain(segment[0]);
        let site = self.site();
        let call = self.b.ins().call(
            self.runtime.splice,
            &[
                self.ctx,
                destination,
                window.from,
                window.len,
                replacement,
                site,
            ],
        );
        let status = self.b.inst_results(call)[0];
        self.release_pointer(segment[0]);
        let done = self.b.create_block();
        self.b.ins().brif(status, failed, &[], done, &[]);
        self.b.switch_to_block(done);
        let values = self.load_element(destination, backing.layout);
        self.store_target(backing, &values)
    }
}
