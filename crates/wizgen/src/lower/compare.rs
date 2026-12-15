use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::ordered::{FAILED, SEARCH_FAILED, Search};
use wizir::builtin::Builtin as B;
use wizir::code::{Op, Reg};

use super::arithmetic::integer_condition;
use super::body::Emit;
use super::metadata::representation;
use super::places::Target;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn borrowed(&mut self, reg: Reg) -> Result<Value, String> {
        let layout = self.read_layout(reg)?;
        let size = self.compiler.layouts.layout(layout).value_size.max(1);
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        let address = self.b.ins().stack_addr(types::I64, slot, 0);
        let values = self.read(reg)?;
        self.store_element(address, layout, &values)?;
        Ok(address)
    }

    pub(super) fn failed_if(&mut self, failed: Value) {
        let valid = self.b.create_block();
        let unwind = self.plan(self.body.unwind[self.pc]);
        self.b.ins().brif(failed, unwind, &[], valid, &[]);
        self.b.switch_to_block(valid);
    }

    pub(super) fn compare_aggregate(
        &mut self,
        op: Op,
        dst: Reg,
        left: Reg,
        right: Reg,
    ) -> Result<(), String> {
        let layout = self.read_layout(left)?;
        let ty = self.compiler.layouts.layout(layout).ty;
        let shape = self
            .compiler
            .layouts
            .types()
            .get(ty)
            .ok_or("missing comparable type")?;
        let repr = self
            .b
            .ins()
            .iconst(types::I32, representation(shape)? as i64);
        let left = self.borrowed(left)?;
        let right = self.borrowed(right)?;
        let site = self.site();
        let call = self
            .b
            .ins()
            .call(self.runtime.order, &[self.ctx, repr, left, right, site]);
        let order = self.b.inst_results(call)[0];
        let failed = self
            .b
            .ins()
            .icmp_imm_s(IntCC::Equal, order, i64::from(FAILED));
        self.failed_if(failed);
        let result = self
            .b
            .ins()
            .icmp_imm_s(integer_condition(op, false), order, 0);
        self.write(dst, &[result])
    }

    pub(super) fn search(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        let search = match kind {
            B::ListContains | B::ListIndexOf => Search::First,
            B::ListInsertionPoint => Search::LowerBound,
            B::ListMin => Search::Min,
            B::ListMax => Search::Max,
            _ => unreachable!("a sequence search"),
        };
        let key = match search {
            Search::First | Search::LowerBound => self.borrowed(start + 1)?,
            Search::Min | Search::Max => self.b.ins().iconst(types::I64, 0),
        };
        let items = self.borrowed(start)?;
        let action = self.b.ins().iconst(types::I32, search as i64);
        let site = self.site();
        let call = self
            .b
            .ins()
            .call(self.runtime.search, &[self.ctx, items, action, key, site]);
        let index = self.b.inst_results(call)[0];
        let failed = self.b.ins().icmp_imm_s(IntCC::Equal, index, SEARCH_FAILED);
        self.failed_if(failed);
        match kind {
            B::ListMin | B::ListMax => {
                let sequence = self.sequence(start)?;
                let layout = self.read_layout(start)?;
                self.lookup(dst, sequence, layout, index, None)
            }
            B::ListInsertionPoint => self.write(dst, &[index]),
            B::ListContains | B::ListIndexOf => {
                let present = self
                    .b
                    .ins()
                    .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, index, 0);
                if kind == B::ListContains {
                    self.write(dst, &[present])
                } else {
                    self.option_if(dst, present, |emit, option| {
                        let (some, payload) = emit.some_storage(option);
                        emit.b
                            .ins()
                            .store(MemFlagsData::trusted(), index, payload, 0);
                        Ok(some)
                    })
                }
            }
            _ => unreachable!("a sequence search"),
        }
    }

    pub(super) fn reorder(
        &mut self,
        kind: B,
        start: Reg,
        target: Target,
    ) -> Result<[Value; 3], String> {
        let values = self.load_target(target)?;
        let sequence = self.reserve(target, &values, 0)?;
        let site = self.site();
        let call = if kind == B::ListSwap {
            let a = self.single(start + 1)?;
            let b = self.single(start + 2)?;
            self.b
                .ins()
                .call(self.runtime.swap, &[self.ctx, sequence[0], a, b, site])
        } else {
            self.b
                .ins()
                .call(self.runtime.sort, &[self.ctx, sequence[0], site])
        };
        let status = self.b.inst_results(call)[0];
        self.failed_if(status);
        Ok(sequence)
    }
}
