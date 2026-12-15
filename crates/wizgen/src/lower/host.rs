use std::collections::HashSet;
use std::mem::{offset_of, size_of};

use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizexec::compiled::bridge::{Arguments, Operation};
use wizir::builtin::Builtin as B;
use wizir::code::{Reg, TypeId};

use super::body::Emit;
use super::layouts::{Form, Scalar};
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn host_call(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Arguments>() as u32,
            3,
        ));
        let args = self.b.ins().stack_addr(types::I64, slot, 0);
        let source = self.guest.map(|guest| {
            let span = guest.body.spans[self.pc];
            [guest.body.module.0, span.start, span.end]
        });
        for (i, at) in [
            offset_of!(Arguments, module),
            offset_of!(Arguments, start),
            offset_of!(Arguments, end),
        ]
        .into_iter()
        .enumerate()
        {
            let word = if let Some(words) = source {
                self.b.ins().iconst(types::I32, i64::from(words[i]))
            } else {
                self.b.ins().load(
                    types::I32,
                    MemFlagsData::trusted(),
                    self.ctx,
                    abi::INDIRECT_SOURCE + 4 * i as i32,
                )
            };
            self.b
                .ins()
                .store(MemFlagsData::trusted(), word, args, at as i32);
        }
        let zero = self.b.ins().iconst(types::I64, 0);
        let mut data = args;
        let mut len = zero;
        let mut first = zero;
        let mut second = zero;
        let operation = match kind {
            B::Print | B::IoEprint | B::IoWrite | B::EnvVar => {
                let text = self.single(start)?;
                len = self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), text, abi::TEXT_LEN);
                data = self.b.ins().iadd_imm_s(text, i64::from(abi::TEXT_BYTES));
                match kind {
                    B::Print => Operation::Print,
                    B::IoEprint => Operation::Error,
                    B::IoWrite => Operation::Write,
                    B::EnvVar => Operation::EnvVar,
                    _ => unreachable!(),
                }
            }
            B::IoWriteBytes => {
                let [buffer, from, length] = self.sequence(start)?;
                let base = self
                    .b
                    .ins()
                    .iadd_imm_s(buffer, i64::from(abi::BUFFER_ELEMENTS));
                data = self.b.ins().iadd(base, from);
                len = length;
                Operation::Write
            }
            B::IoFlush => Operation::Flush,
            B::EnvArgs => Operation::Args,
            B::EnvExecutable => Operation::Executable,
            B::TimeNowMs => Operation::NowMs,
            B::TimeMonotonicMs => Operation::MonotonicMs,
            B::RandomFloat => Operation::RandomFloat,
            B::IoReadLine => Operation::ReadLine,
            B::TimeSleepMs | B::IoReadBytes | B::Exit => {
                first = self.single(start)?;
                match kind {
                    B::TimeSleepMs => Operation::SleepMs,
                    B::IoReadBytes => Operation::ReadBytes,
                    B::Exit => Operation::Exit,
                    _ => unreachable!(),
                }
            }
            B::RandomInt => {
                first = self.single(start)?;
                second = self.single(start + 1)?;
                Operation::RandomInt
            }
            B::IoReadUntil => {
                let byte = self.single(start)?;
                first = self.b.ins().uextend(types::I64, byte);
                second = self.single(start + 1)?;
                Operation::ReadUntil
            }
            _ => {
                return Err(format!(
                    "unsupported native ambient host operation {kind:?}"
                ));
            }
        };

        let result_layout = if kind == B::Exit {
            None
        } else {
            let layout = self.result_layout()?;
            let ty = self.compiler.layouts.layout(layout).ty;
            self.host_result_layouts(ty)?;
            Some(layout)
        };
        let layout = result_layout
            .filter(|&id| !matches!(self.compiler.layouts.layout(id).form, Form::Scalar(_)))
            .unwrap_or(LayoutId::ABSENT);
        let layout = self.b.ins().iconst(types::I32, i64::from(layout.0 as i32));
        for (offset, value) in [
            (offset_of!(Arguments, data), data),
            (offset_of!(Arguments, len), len),
            (offset_of!(Arguments, first), first),
            (offset_of!(Arguments, second), second),
        ] {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, args, offset as i32);
        }
        self.b.ins().store(
            MemFlagsData::trusted(),
            layout,
            args,
            offset_of!(Arguments, layout) as i32,
        );
        let result =
            self.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let result = self.b.ins().stack_addr(types::I64, result, 0);
        let operation = self.b.ins().iconst(types::I32, operation as i64);
        let site = self.site();
        let call = self.b.ins().call(
            self.runtime.host,
            &[self.ctx, operation, args, result, site],
        );
        if kind == B::Exit {
            self.propagate();
            return Ok(());
        }
        let status = self.b.inst_results(call)[0];
        let ready = self.b.create_block();
        let failed = self.failure_block();
        self.b.ins().brif(status, failed, &[], ready, &[]);
        self.b.switch_to_block(ready);
        self.host_result(
            dst,
            result_layout.expect("a returning host call has a layout"),
            result,
        )
    }

    fn host_result_layouts(&mut self, root: TypeId) -> Result<(), String> {
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        while let Some(ty) = pending.pop() {
            if !seen.insert(ty) {
                continue;
            }
            let id = self.compiler.layout(ty)?;
            let layout = self.compiler.layouts.layout(id);
            if let Form::Sequence { element } = layout.form {
                pending.push(element);
            }
            pending.extend(layout.fields.iter().map(|field| field.ty));
            pending.extend(
                layout
                    .variants
                    .iter()
                    .flat_map(|variant| variant.fields.iter().map(|field| field.ty)),
            );
        }
        Ok(())
    }

    fn host_result(&mut self, dst: Reg, layout: LayoutId, result: Value) -> Result<(), String> {
        match self.compiler.layouts.layout(layout).form {
            Form::Scalar(Scalar::Unit) => self.write(dst, &[]),
            Form::Scalar(_) => {
                let parts = parts(self.compiler.layouts.layout(layout));
                let [ty] = parts.as_slice() else {
                    return Err("host scalar result needs one machine word".to_owned());
                };
                let value = self.b.ins().load(*ty, MemFlagsData::trusted(), result, 0);
                self.write(dst, &[value])
            }
            Form::Sequence { .. } => {
                let buffer = self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), result, 0);
                self.full_buffer(dst, buffer)
            }
            _ => {
                let value = self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), result, 0);
                self.write(dst, &[value])
            }
        }
    }
}
