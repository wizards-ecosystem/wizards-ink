use cranelift::codegen::ir::{FuncRef, MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Type as Machine, Value, types};
use wizir::code::{Numeric, Op, Reg};
use wizir::numeric::{NumKind, NumOp};

use super::arithmetic::integer_condition;
use super::body::Emit;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn numeric(
        &mut self,
        dst: Reg,
        left: Reg,
        right: Option<Reg>,
        numeric: Numeric,
    ) -> Result<(), String> {
        if matches!(
            numeric.op,
            NumOp::BitAnd | NumOp::BitOr | NumOp::BitXor | NumOp::BitNot
        ) {
            return self.bits(dst, left, right, numeric);
        }

        let opcode = wizexec::compiled::numeric::opcode(numeric);
        let (_, out) = self.number_call(self.runtime.numeric, opcode, left, right)?;
        let layout = self.result_layout()?;
        let values = self.math_result(out, layout)?;
        self.write(dst, &values)
    }

    pub(super) fn number_call(
        &mut self,
        entry: FuncRef,
        opcode: u32,
        left: Reg,
        right: Option<Reg>,
    ) -> Result<(Value, Value), String> {
        let zero = self.b.ins().iconst(types::I64, 0);
        let mut words = |reg| -> Result<[Value; 2], String> {
            let values = self.read(reg)?;
            match values.as_slice() {
                [one] => Ok([self.word(*one), zero]),
                [low, high] => Ok([*low, *high]),
                _ => Err("native numeric operands need one or two machine words".to_owned()),
            }
        };
        let [left_low, left_high] = words(left)?;
        let [right_low, right_high] = right.map(words).transpose()?.unwrap_or([zero, zero]);
        let slot =
            self.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
        let out = self.b.ins().stack_addr(types::I64, slot, 0);
        let opcode = self.b.ins().iconst(types::I32, i64::from(opcode));
        let site = self.site();
        let call = self.b.ins().call(
            entry,
            &[
                self.ctx, opcode, left_low, left_high, right_low, right_high, out, site,
            ],
        );
        let status = self.b.inst_results(call)[0];
        let failed = self.b.ins().icmp_imm_s(
            IntCC::Equal,
            status,
            i64::from(wizexec::compiled::abi::UNWINDING),
        );
        let failure = self.plan(self.body.unwind[self.pc]);
        let continued = self.b.create_block();
        self.b.ins().brif(failed, failure, &[], continued, &[]);
        self.b.switch_to_block(continued);
        Ok((status, out))
    }

    pub(super) fn math_result(
        &mut self,
        out: Value,
        layout: wizexec::compiled::abi::LayoutId,
    ) -> Result<Vec<Value>, String> {
        let machine = parts(self.compiler.layouts.layout(layout));
        if machine.len() > 2 {
            return Err("native math result has more than two machine words".to_owned());
        }
        machine
            .into_iter()
            .enumerate()
            .map(|(index, ty)| {
                let word =
                    self.b
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), out, (index * 8) as i32);
                self.decode_word(word, ty)
            })
            .collect()
    }

    pub(super) fn wide_compare(
        &mut self,
        op: Op,
        dst: Reg,
        left: Reg,
        right: Reg,
        signed: bool,
    ) -> Result<(), String> {
        let left = self.read(left)?;
        let right = self.read(right)?;
        let ([left_low, left_high], [right_low, right_high]) =
            (two_words(left)?, two_words(right)?);
        let high_equal = self.b.ins().icmp(IntCC::Equal, left_high, right_high);
        let low_equal = self.b.ins().icmp(IntCC::Equal, left_low, right_low);
        let equal = self.b.ins().band(high_equal, low_equal);
        let value = match op {
            Op::Eq(..) => equal,
            Op::Ne(..) => {
                let high_not_equal = self.b.ins().icmp(IntCC::NotEqual, left_high, right_high);
                let low_not_equal = self.b.ins().icmp(IntCC::NotEqual, left_low, right_low);
                self.b.ins().bor(high_not_equal, low_not_equal)
            }
            Op::Lt(..) | Op::Le(..) | Op::Gt(..) | Op::Ge(..) => {
                let high =
                    self.b
                        .ins()
                        .icmp(wide_high_condition(op, signed), left_high, right_high);
                let low = self
                    .b
                    .ins()
                    .icmp(integer_condition(op, true), left_low, right_low);
                let tied = self.b.ins().band(high_equal, low);
                self.b.ins().bor(high, tied)
            }
            _ => return Err(format!("native wide comparison does not lower {op:?}")),
        };
        self.write(dst, &[value])
    }

    fn bits(
        &mut self,
        dst: Reg,
        left: Reg,
        right: Option<Reg>,
        numeric: Numeric,
    ) -> Result<(), String> {
        if !matches!(numeric.kind, NumKind::Int(_)) {
            return Err("native bit operation has a non-integer domain".to_owned());
        }
        let left = self.read(left)?;
        let right = right.map(|reg| self.read(reg)).transpose()?;
        if matches!(numeric.op, NumOp::BitNot) {
            if right.is_some() {
                return Err("native unary bit operation has a right operand".to_owned());
            }
            let values = left
                .into_iter()
                .map(|value| self.b.ins().bnot(value))
                .collect::<Vec<_>>();
            return self.write(dst, &values);
        }
        let right = right.ok_or("native binary bit operation is missing its right operand")?;
        if left.len() != right.len() {
            return Err("native bit operation has mismatched operand widths".to_owned());
        }
        let values = left
            .into_iter()
            .zip(right)
            .map(|(left, right)| match numeric.op {
                NumOp::BitAnd => Ok(self.b.ins().band(left, right)),
                NumOp::BitOr => Ok(self.b.ins().bor(left, right)),
                NumOp::BitXor => Ok(self.b.ins().bxor(left, right)),
                _ => Err("native bit lowering received an unsupported operation".to_owned()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.write(dst, &values)
    }

    fn decode_word(&mut self, word: Value, ty: Machine) -> Result<Value, String> {
        match ty {
            types::I64 => Ok(word),
            types::I8 | types::I16 | types::I32 => Ok(self.b.ins().ireduce(ty, word)),
            types::F64 => Ok(self.b.ins().bitcast(types::F64, MemFlagsData::new(), word)),
            types::F32 => {
                let word = self.b.ins().ireduce(types::I32, word);
                Ok(self.b.ins().bitcast(types::F32, MemFlagsData::new(), word))
            }
            _ => Err(format!("native numeric result cannot use {ty}")),
        }
    }
}

fn two_words(values: Vec<Value>) -> Result<[Value; 2], String> {
    values.try_into().map_err(|values: Vec<Value>| {
        format!("expected a 128-bit value, found {} words", values.len())
    })
}

fn wide_high_condition(op: Op, signed: bool) -> IntCC {
    let condition = match op {
        Op::Lt(..) | Op::Le(..) => IntCC::SignedLessThan,
        Op::Gt(..) | Op::Ge(..) => IntCC::SignedGreaterThan,
        _ => unreachable!("wide high comparison only receives ordered comparisons"),
    };
    if signed {
        condition
    } else {
        condition.unsigned()
    }
}
