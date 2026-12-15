use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizexec::compiled::abi::LayoutId;
use wizexec::compiled::characters::Parse;
use wizir::builtin::Builtin as B;
use wizir::code::Reg;

use super::body::Emit;
use super::layouts::Form;

impl<M: Module> Emit<'_, '_, '_, M> {
    fn variant_layout(&mut self, id: LayoutId, tag: usize) -> Result<LayoutId, String> {
        let variant = self
            .compiler
            .layouts
            .layout(id)
            .variants
            .get(tag)
            .ok_or("missing conversion result variant")?;
        let [field] = variant.fields.as_slice() else {
            return Err("a conversion variant needs one field".to_owned());
        };
        self.compiler.layout(field.ty)
    }

    fn layout_word(&mut self, layout: LayoutId) -> Value {
        self.b.ins().iconst(types::I32, i64::from(layout.0))
    }

    pub(super) fn parse_text(&mut self, dst: Reg, kind: B, start: Reg) -> Result<(), String> {
        let id = self.result_layout()?;
        let result = self.layout_word(id);
        let input = self.single(start)?;
        let call = match kind {
            B::IntCharacter => {
                let text = self.variant_layout(id, 0)?;
                if self.compiler.layouts.layout(text).form != Form::Text {
                    return Err("character needs Option<String>".to_owned());
                }
                let text = self.layout_word(text);
                self.b
                    .ins()
                    .call(self.runtime.character, &[self.ctx, result, text, input])
            }
            B::StrReplace => {
                let from = self.single(start + 1)?;
                let to = self.single(start + 2)?;
                self.b
                    .ins()
                    .call(self.runtime.replace, &[self.ctx, result, input, from, to])
            }
            B::StrParseInt | B::StrParseFloat | B::StrParseFloat32 => {
                let error = self.variant_layout(id, 1)?;
                if !matches!(self.compiler.layouts.layout(error).form, Form::Enum { declaration } if declaration == self.compiler.program.world.parse_error)
                {
                    return Err("parse needs a ParseError result".to_owned());
                }
                let error = self.layout_word(error);
                let mode = match kind {
                    B::StrParseInt => Parse::Int,
                    B::StrParseFloat => Parse::Float,
                    _ => Parse::Single,
                };
                let mode = self.b.ins().iconst(types::I32, mode as i64);
                self.b
                    .ins()
                    .call(self.runtime.parse, &[self.ctx, result, error, input, mode])
            }
            _ => unreachable!(),
        };
        let result = self.b.inst_results(call)[0];
        self.allocated(result);
        self.write(dst, &[result])
    }

    pub(super) fn convert_bytes(&mut self, dst: Reg, kind: B, source: Reg) -> Result<(), String> {
        let result = self.result_layout()?;
        let layout = self.layout_word(result);
        if kind == B::BytesDecodeUtf8 {
            let text = self.variant_layout(result, 0)?;
            let error = self.variant_layout(result, 1)?;
            if self.compiler.layouts.layout(text).form != Form::Text
                || !matches!(self.compiler.layouts.layout(error).form, Form::Struct { declaration } if declaration == self.compiler.program.world.utf8_error)
            {
                return Err("decode_utf8 needs Result<String, Utf8Error>".to_owned());
            }
            let text = self.layout_word(text);
            let error = self.layout_word(error);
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
