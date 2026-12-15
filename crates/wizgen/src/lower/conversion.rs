use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, types};
use wizir::builtin::Builtin as B;
use wizir::code::Reg;

use super::body::Emit;
use super::layouts::Form;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn convert_bytes(&mut self, dst: Reg, kind: B, source: Reg) -> Result<(), String> {
        let result = self.result_layout()?;
        let layout = self.b.ins().iconst(types::I32, i64::from(result.0));
        if kind == B::BytesDecodeUtf8 {
            let variants = &self.compiler.layouts.layout(result).variants;
            let [ok, err] = variants.as_slice() else {
                return Err("decode_utf8 needs a Result".to_owned());
            };
            let ([text], [error]) = (ok.fields.as_slice(), err.fields.as_slice()) else {
                return Err("invalid UTF-8 result payloads".to_owned());
            };
            let (text, error) = (text.ty, error.ty);
            let text = self.compiler.layout(text)?;
            let error = self.compiler.layout(error)?;
            if self.compiler.layouts.layout(text).form != Form::Text
                || !matches!(self.compiler.layouts.layout(error).form, Form::Struct { declaration } if declaration == self.compiler.program.world.utf8_error)
            {
                return Err("decode_utf8 needs Result<String, Utf8Error>".to_owned());
            }
            let text = self.b.ins().iconst(types::I32, i64::from(text.0));
            let error = self.b.ins().iconst(types::I32, i64::from(error.0));
            let bytes = self.borrowed(source)?;
            let call = self.b.ins().call(
                self.runtime.decode_utf8,
                &[self.ctx, layout, text, error, bytes],
            );
            let value = self.b.inst_results(call)[0];
            self.allocated(value);
            return self.write(dst, &[value]);
        }

        let (entry, input) = match kind {
            B::StrEncodeUtf8 => (self.runtime.encode_utf8, self.single(source)?),
            B::ListToBytes => (self.runtime.list_to_bytes, self.borrowed(source)?),
            _ => unreachable!(),
        };
        let call = self.b.ins().call(entry, &[self.ctx, layout, input]);
        let buffer = self.b.inst_results(call)[0];
        self.allocated(buffer);
        self.full_buffer(dst, buffer)
    }
}
