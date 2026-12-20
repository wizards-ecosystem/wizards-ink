use std::mem::{offset_of, size_of};

use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizexec::compiled::bridge::{Argument, Arguments};
use wizir::builtin::Builtin as B;
use wizir::code::{Mode, Reg, Writeback};

use super::body::Emit;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn host_call(
        &mut self,
        dst: Reg,
        declaration: wizir::run_world::BuiltinDeclaration,
        start: Reg,
        count: u32,
        writes: &[Writeback],
    ) -> Result<(), String> {
        let builtin = declaration.id.0;
        let kind = declaration.row.kind;
        let row = wizir::language::functions()
            .get(builtin as usize)
            .ok_or("native host builtin has no catalogue row")?;
        if !std::ptr::eq(row, declaration.row) {
            return Err("native host call does not match its builtin declaration".to_owned());
        }
        if row.params.len() != count as usize {
            return Err("native host call has the wrong argument count".to_owned());
        }
        let first = match writes {
            [] => None,
            [write] if write.param == 0 && row.first_inout => {
                let target = self.project(write.source.place, true)?;
                if target.window.is_some() {
                    return Err("a host inout argument cannot be a slice".to_owned());
                }
                let values = self.load_target(target)?;
                let copied = write.source.mode == Mode::Copy;
                if self.counted_layout(target.layout) {
                    if copied {
                        self.retain(values[0]);
                    } else {
                        self.move_out(target, values[0]);
                    }
                }
                Some((target, copied, values))
            }
            _ => return Err("native host builtin needs one first inout place".to_owned()),
        };
        if row.first_inout != first.is_some() {
            return Err("native host builtin inout does not match its declaration".to_owned());
        }

        let arg_bytes = size_of::<Argument>()
            .checked_mul(count as usize)
            .and_then(|size| u32::try_from(size).ok())
            .ok_or("native host argument block exceeds u32")?;
        let arg_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            arg_bytes.max(1),
            3,
        ));
        let values = self.b.ins().stack_addr(types::I64, arg_slot, 0);
        for index in 0..count {
            let layout = if index == 0 {
                first.as_ref().map(|(target, ..)| target.layout)
            } else {
                None
            }
            .map_or_else(|| self.read_layout(start + index), Ok)?;
            self.compiler
                .layouts
                .prepare_bridge(&self.compiler.program.world, layout)?;
            if matches!(
                kind,
                B::NativeCall | B::NativeTwin | B::ComponentInstantiate
            ) {
                let signatures = self
                    .compiler
                    .layouts
                    .prepare_callbacks(&self.compiler.program.world, layout)?;
                for ty in signatures {
                    if !self.compiler.callbacks.contains_key(&ty) {
                        let adapter = super::tasks::define_callback(self.compiler, ty)?;
                        self.compiler.callbacks.insert(ty, adapter);
                    }
                }
            }
            let offset = i64::from(index) * size_of::<Argument>() as i64;
            let address = self.b.ins().iadd_imm_s(values, offset);
            let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
            self.b.ins().store(
                MemFlagsData::trusted(),
                id,
                address,
                offset_of!(Argument, layout) as i32,
            );
            let data = self
                .b
                .ins()
                .iadd_imm_s(address, offset_of!(Argument, data) as i64);
            let components = match (index, &first) {
                (0, Some((.., values))) => values.clone(),
                _ => self.read(start + index)?,
            };
            self.store_element(data, layout, &components)?;
        }

        let result_layout = if kind == B::Exit {
            LayoutId::ABSENT
        } else {
            let layout = self.result_layout()?;
            self.compiler
                .layouts
                .prepare_bridge(&self.compiler.program.world, layout)?;
            layout
        };
        let args_slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size_of::<Arguments>() as u32,
            3,
        ));
        let args = self.b.ins().stack_addr(types::I64, args_slot, 0);
        let source = self.guest.map(|guest| {
            let span = guest.body.spans[self.pc];
            [guest.body.module.0, span.start, span.end]
        });
        for (index, offset) in [
            offset_of!(Arguments, module),
            offset_of!(Arguments, start),
            offset_of!(Arguments, end),
        ]
        .into_iter()
        .enumerate()
        {
            let word = if let Some(words) = source {
                self.b.ins().iconst(types::I32, i64::from(words[index]))
            } else {
                self.b.ins().load(
                    types::I32,
                    MemFlagsData::trusted(),
                    self.ctx,
                    abi::INDIRECT_SOURCE + 4 * index as i32,
                )
            };
            self.b
                .ins()
                .store(MemFlagsData::trusted(), word, args, offset as i32);
        }
        for (offset, word) in [
            (offset_of!(Arguments, layout), result_layout.0),
            (offset_of!(Arguments, count), count),
        ] {
            let value = self.b.ins().iconst(types::I32, i64::from(word));
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, args, offset as i32);
        }
        self.b.ins().store(
            MemFlagsData::trusted(),
            values,
            args,
            offset_of!(Arguments, values) as i32,
        );

        let result_slot =
            self.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 24, 3));
        let result = self.b.ins().stack_addr(types::I64, result_slot, 0);
        let builtin = self.b.ins().iconst(types::I32, i64::from(builtin));
        let site = self.site();
        let foreign = matches!(
            kind,
            B::NativeCall | B::ComponentInstantiate | B::ComponentCall | B::ComponentClose
        );
        let previous = if foreign { self.link_caller() } else { None };
        let call = self
            .b
            .ins()
            .call(self.runtime.host, &[self.ctx, builtin, args, result, site]);
        if foreign {
            self.unlink_caller(previous);
        }
        if kind == B::Exit {
            self.propagate();
            return Ok(());
        }
        let status = self.b.inst_results(call)[0];
        let ready = self.b.create_block();
        let Some((target, copied, values)) = first else {
            let failed = self.failure_block();
            self.b.ins().brif(status, failed, &[], ready, &[]);
            self.b.switch_to_block(ready);
            let output = self.load_element(result, result_layout);
            return self.write(dst, &output);
        };
        let failed = self.b.create_block();
        self.b.ins().brif(status, failed, &[], ready, &[]);
        self.b.switch_to_block(failed);
        self.b.set_cold_block(failed);
        let program = self.compiler.program;
        let pending = &program.cleanups[self.guest().body.unwind[self.pc] as usize].entries;
        let mut owners = Vec::new();
        for reg in (1..count).rev().map(|index| start + index) {
            if pending
                .iter()
                .any(|drop| drop.slot == reg && drop.holds_resource)
            {
                owners.extend(self.take(reg));
            } else {
                self.release(reg);
            }
        }
        if self.counted_layout(target.layout) {
            owners.push(values[0]);
        }
        self.abandon_delivered(&owners);
        self.suspended_failure();
        self.b.switch_to_block(ready);
        if self.counted_layout(target.layout) && copied {
            self.release_pointer(values[0]);
        } else {
            self.store_target(target, &values)?;
        }
        let output = self.load_element(result, result_layout);
        self.write(dst, &output)
    }
}
