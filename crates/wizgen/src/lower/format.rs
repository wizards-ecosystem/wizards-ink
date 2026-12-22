use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use std::mem::offset_of;
use wizexec::compiled::text::{Kind, Part, format_words};
use wizir::code::Reg;
use wizir::expr::FormatSpec;
use wizir::numeric::{FloatKind, IntKind};

use super::body::Emit;
use super::layouts::{Form, Scalar};

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn render(
        &mut self,
        dst: Reg,
        start: Reg,
        count: u32,
        spec: Option<FormatSpec>,
    ) -> Result<(), String> {
        let size = count
            .max(1)
            .checked_mul(size_of::<Part>() as u32)
            .filter(|&bytes| i32::try_from(bytes).is_ok())
            .ok_or("text arguments exceed the stack slot offset range")?;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        let array = self.b.ins().stack_addr(types::I64, slot, 0);
        for index in 0..count {
            self.part(
                start + index,
                array,
                (index as usize * size_of::<Part>()) as i32,
            )?;
        }
        let id = self.result_layout()?;
        let words = spec.map_or([0; 3], format_words);
        let [layout, count, flags, width, precision] = [id.0, count, words[0], words[1], words[2]]
            .map(|word| self.b.ins().iconst(types::I32, i64::from(word)));
        let call = self.b.ins().call(
            self.runtime.render,
            &[self.ctx, layout, array, count, flags, width, precision],
        );
        let result = self.b.inst_results(call)[0];
        self.allocated(result);
        self.write(dst, &[result])
    }

    fn part(&mut self, reg: Reg, array: Value, offset: i32) -> Result<(), String> {
        let id = self.read_layout(reg)?;
        let form = self.compiler.layouts.layout(id).form;
        let (kind, integer) = match form {
            Form::Text => (Kind::Text, None),
            Form::Scalar(scalar) => match scalar {
                Scalar::Unit => (Kind::Unit, None),
                Scalar::Bool => (Kind::Bool, None),
                Scalar::Float => (Kind::Float, None),
                Scalar::Int => (Kind::Integer, Some(IntKind::I64)),
                Scalar::Fixed(kind) => (Kind::Integer, Some(kind)),
                Scalar::Raw(FloatKind::F32) => (Kind::Raw32, None),
                Scalar::Raw(FloatKind::F64) => (Kind::Raw64, None),
            },
            Form::Sequence { .. } => (Kind::Sequence, None),
            Form::Callable
            | Form::Bridge
            | Form::Environment
            | Form::Channel { .. }
            | Form::Task { .. }
            | Form::Handle { .. }
            | Form::Fault
            | Form::Cell
            | Form::Erased
            | Form::Dictionary
            | Form::Boxed
            | Form::Store(_)
            | Form::Struct { .. }
            | Form::Tuple
            | Form::Enum { .. } => (Kind::Block, None),
        };
        let domain = integer.map_or(0, |domain| {
            IntKind::ALL
                .iter()
                .position(|&k| k == domain)
                .expect("known integer domain")
        });
        let zero = self.b.ins().iconst(types::I64, 0);
        let (low, high, data) = match kind {
            Kind::Text => (zero, zero, self.single(reg)?),
            Kind::Sequence | Kind::Block => (zero, zero, self.borrowed(reg)?),
            _ => {
                let values = self.read(reg)?;
                (
                    values.first().map_or(zero, |&v| self.word(v)),
                    values.get(1).copied().unwrap_or(zero),
                    zero,
                )
            }
        };
        let kind = self.b.ins().iconst(types::I32, kind as i64);
        let domain = self.b.ins().iconst(types::I32, domain as i64);
        for (at, value) in [
            (offset_of!(Part, kind), kind),
            (offset_of!(Part, integer), domain),
            (offset_of!(Part, low), low),
            (offset_of!(Part, high), high),
            (offset_of!(Part, data), data),
        ] {
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, array, offset + at as i32);
        }
        Ok(())
    }

    pub(super) fn word(&mut self, value: Value) -> Value {
        let bits = match self.b.func.dfg.value_type(value) {
            types::F32 => self.b.ins().bitcast(types::I32, MemFlagsData::new(), value),
            types::F64 => return self.b.ins().bitcast(types::I64, MemFlagsData::new(), value),
            types::I64 => return value,
            _ => value,
        };
        self.b.ins().uextend(types::I64, bits)
    }
}
