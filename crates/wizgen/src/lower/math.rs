use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC};
use wizir::builtin::Builtin as B;
use wizir::code::Reg;
use wizir::numeric::{Family, IntKind, Target};

use super::body::Emit;
use super::layouts::{Form, Scalar};

fn source(scalar: Scalar) -> Result<Target, String> {
    Ok(match scalar {
        Scalar::Int => Target::Int(IntKind::I64),
        Scalar::Fixed(kind) => Target::Int(kind),
        Scalar::Float => Target::Float,
        Scalar::Raw(kind) => Target::Raw(kind),
        _ => return Err(format!("math needs a numeric source, found {scalar:?}")),
    })
}

fn optional(kind: B) -> bool {
    matches!(
        kind,
        B::Convert { checked: true, .. }
            | B::Integer(Family::Checked, _)
            | B::CheckedAddFloat
            | B::CheckedSubFloat
            | B::CheckedMulFloat
            | B::CheckedDivFloat
            | B::CheckedRemFloat
            | B::CheckedSqrt
    )
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn math(&mut self, dst: Reg, kind: B, start: Reg, count: u32) -> Result<(), String> {
        if !(1..=2).contains(&count) {
            return Err(format!("math {kind:?} needs one or two arguments"));
        }
        let source_layout = self.read_layout(start)?;
        let Form::Scalar(scalar) = self.compiler.layouts.layout(source_layout).form else {
            return Err(format!("math {kind:?} needs a scalar source"));
        };
        let source = source(scalar)?;
        let opcode = wizexec::compiled::math::opcode(kind, source)
            .ok_or_else(|| format!("native math does not lower {kind:?} from {source:?}"))?;
        let right = if count == 2 { Some(start + 1) } else { None };
        let (status, out) = self.number_call(self.runtime.math, opcode, start, right)?;
        if optional(kind) {
            let inside = self.b.ins().icmp_imm_s(
                IntCC::NotEqual,
                status,
                i64::from(wizexec::compiled::math::NONE),
            );
            return self.option_if(dst, inside, |emit, option| {
                let payload = emit.compiler.layouts.layout(option).variant_field(0, 0)?.ty;
                let payload = emit.compiler.layout(payload)?;
                if !matches!(emit.compiler.layouts.layout(payload).form, Form::Scalar(_)) {
                    return Err("checked math needs a scalar Option payload".to_owned());
                }
                let (some, storage) = emit.some_storage(option)?;
                let values = emit.math_result(out, payload)?;
                emit.store_element(storage, payload, &values)?;
                Ok(some)
            });
        }
        let absent = self.b.ins().icmp_imm_s(
            IntCC::Equal,
            status,
            i64::from(wizexec::compiled::math::NONE),
        );
        self.invalid_if(absent);
        let layout = self.result_layout()?;
        if !matches!(self.compiler.layouts.layout(layout).form, Form::Scalar(_)) {
            return Err("math needs a scalar result".to_owned());
        }
        let values = self.math_result(out, layout)?;
        self.write(dst, &values)
    }
}
