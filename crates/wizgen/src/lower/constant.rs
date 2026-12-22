use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi;
use wizir::code::{Reg, Shape};
use wizir::ids::ConstId;

use super::body::Emit;
use super::layouts::Form;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn constant(&mut self, dst: Reg, id: ConstId) -> Result<(), String> {
        let target = self.compiler.program.consts[id.0 as usize];
        let body = self.compiler.program.body(target);
        if matches!(
            self.compiler.program.types.get(body.result),
            Some(Shape::Never)
        ) {
            return self.call(dst, target, 0, 0, 0);
        }
        let layout = self.result_layout()?;
        let layout = self.compiler.layouts.layout(layout);
        let counted = !matches!(layout.form, Form::Scalar(_));
        let components = parts(layout);
        let base = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            self.ctx,
            abi::CONTEXT_CONSTANTS,
        );
        let offset = i64::from(id.0) * size_of::<abi::Constant>() as i64;
        let slot = self.b.ins().iadd_imm_s(base, offset);
        let state = self.b.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            slot,
            abi::CONSTANT_STATE,
        );
        let ready = self
            .b
            .ins()
            .icmp_imm_s(IntCC::Equal, state, i64::from(abi::READY));
        let use_value = self.b.create_block();
        let missing = self.b.create_block();
        self.b.ins().brif(ready, use_value, &[], missing, &[]);
        self.b.switch_to_block(missing);
        self.initialize(slot, state, target, counted)?;
        self.b.ins().jump(use_value, &[]);
        self.b.switch_to_block(use_value);
        let values = components
            .into_iter()
            .enumerate()
            .map(|(i, ty)| {
                self.b.ins().load(
                    ty,
                    MemFlagsData::trusted(),
                    slot,
                    abi::CONSTANT_WORDS + 8 * i as i32,
                )
            })
            .collect::<Vec<_>>();
        if counted {
            self.retain(values[0]);
        }
        self.write(dst, &values)
    }

    fn initialize(
        &mut self,
        slot: Value,
        state: Value,
        target: wizir::code::BodyId,
        counted: bool,
    ) -> Result<(), String> {
        let replay = self.b.create_block();
        let first = self.b.create_block();
        let failed = self.b.create_block();
        let trace = self.b.create_block();
        let store = self.b.create_block();
        self.b.ins().brif(state, replay, &[], first, &[]);
        self.b.switch_to_block(replay);
        self.b.ins().call(self.runtime.replay, &[self.ctx, slot]);
        self.b.ins().jump(trace, &[]);

        self.b.switch_to_block(first);
        let function = self.compiler.declare(target)?;
        let function = self
            .compiler
            .module
            .declare_func_in_func(function, self.b.func);
        self.require_frame();
        self.synthetic();
        let call = self.b.ins().call(function, &[self.ctx]);
        let results = self.b.inst_results(call).to_vec();
        self.b.ins().brif(results[0], failed, &[], store, &[]);
        self.b.switch_to_block(failed);
        self.b.ins().call(self.runtime.remember, &[self.ctx, slot]);
        self.b.ins().jump(trace, &[]);

        self.b.switch_to_block(trace);
        let site = self.site();
        self.b.ins().call(self.runtime.trace, &[self.ctx, site]);
        self.propagate();

        self.b.switch_to_block(store);
        if counted {
            // Another task may have filled the slot while this one was evaluating.
            let filled = self.b.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                slot,
                abi::CONSTANT_OWNER,
            );
            self.release_pointer(filled);
        }
        for (index, &value) in results[1..].iter().enumerate() {
            self.b.ins().store(
                MemFlagsData::trusted(),
                value,
                slot,
                abi::CONSTANT_WORDS + 8 * index as i32,
            );
        }
        if counted {
            self.b.ins().store(
                MemFlagsData::trusted(),
                results[1],
                slot,
                abi::CONSTANT_OWNER,
            );
        }
        let ready = self.b.ins().iconst(types::I32, i64::from(abi::READY));
        self.b
            .ins()
            .store(MemFlagsData::trusted(), ready, slot, abi::CONSTANT_STATE);
        Ok(())
    }
}
