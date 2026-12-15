use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::text::{Parts, Transform};
use wizir::builtin::Builtin as B;
use wizir::code::Reg;

use super::body::Emit;
use super::layouts::Form;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn text_builtin(
        &mut self,
        dst: Reg,
        kind: B,
        start: Reg,
        count: u32,
    ) -> Result<(), String> {
        if count == 1
            && let Some(class) = wizexec::compiled::characters::class(kind)
        {
            let text = self.single(start)?;
            let class = self.b.ins().iconst(types::I32, i64::from(class));
            let call = self.b.ins().call(self.runtime.class, &[text, class]);
            let pass = self.b.inst_results(call)[0];
            return self.write(dst, &[pass]);
        }
        match kind {
            B::StrCodePoint if count == 1 => {
                let text = self.single(start)?;
                let site = self.site();
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.code_point, &[self.ctx, text, site]);
                let code = self.b.inst_results(call)[0];
                let failed = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, code, 0);
                let unwind = self.plan(self.body.unwind[self.pc]);
                let valid = self.b.create_block();
                self.b.ins().brif(failed, unwind, &[], valid, &[]);
                self.b.switch_to_block(valid);
                self.write(dst, &[code])
            }
            B::IntCharacter | B::StrParseInt | B::StrParseFloat | B::StrParseFloat32
                if count == 1 =>
            {
                self.parse_text(dst, kind, start)
            }
            B::StrReplace if count == 3 => self.parse_text(dst, kind, start),
            B::ListJoin if count == 2 => {
                let layout = self.result_layout()?;
                let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let list = self.borrowed(start)?;
                let separator = self.single(start + 1)?;
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.text_join,
                    &[self.ctx, layout, list, separator, site],
                );
                let result = self.b.inst_results(call)[0];
                self.text_result(dst, result)
            }
            B::StrChars | B::StrLines | B::StrSplit
                if count == 1 + u32::from(kind == B::StrSplit) =>
            {
                let mode = match kind {
                    B::StrChars => Parts::Chars,
                    B::StrLines => Parts::Lines,
                    _ => Parts::Split,
                };
                let layout = self.result_layout()?;
                let element = self.element_layout(layout)?;
                if self.compiler.layouts.layout(element).form != Form::Text {
                    return Err("string parts require List<String>".to_owned());
                }
                let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let element = self.b.ins().iconst(types::I32, i64::from(element.0));
                let text = self.single(start)?;
                let separator = if mode == Parts::Split {
                    self.single(start + 1)?
                } else {
                    self.b.ins().iconst(types::I64, 0)
                };
                let mode = self.b.ins().iconst(types::I32, mode as i64);
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.text_parts,
                    &[self.ctx, layout, element, text, separator, mode, site],
                );
                let buffer = self.b.inst_results(call)[0];
                self.require_text_result(buffer);
                self.full_buffer(dst, buffer)
            }
            B::StrLen | B::StrByteCount if count == 1 => {
                let text = self.single(start)?;
                let mode = self
                    .b
                    .ins()
                    .iconst(types::I32, i64::from(kind == B::StrByteCount));
                let call = self.b.ins().call(self.runtime.text_length, &[text, mode]);
                let length = self.b.inst_results(call)[0];
                self.write(dst, &[length])
            }
            B::StrContains | B::StrStartsWith | B::StrEndsWith if count == 2 => {
                let text = self.single(start)?;
                let pattern = self.single(start + 1)?;
                let mode = match kind {
                    B::StrContains => 0,
                    B::StrStartsWith => 1,
                    B::StrEndsWith => 2,
                    _ => unreachable!(),
                };
                let mode = self.b.ins().iconst(types::I32, mode);
                let call = self
                    .b
                    .ins()
                    .call(self.runtime.text_match, &[text, pattern, mode]);
                let matched = self.b.inst_results(call)[0];
                self.write(dst, &[matched])
            }
            B::StrSlice | B::StrByteSlice if count == 2 => {
                let text = self.single(start)?;
                let (from, to, inclusive) = self.range(start + 1)?;
                let layout = self.result_layout()?;
                if self.compiler.layouts.layout(layout).form != Form::Text {
                    return Err("string slice needs a String result".to_owned());
                }
                let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let byte_mode = self
                    .b
                    .ins()
                    .iconst(types::I8, i64::from(kind == B::StrByteSlice));
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.text_slice,
                    &[self.ctx, layout, text, from, to, inclusive, byte_mode, site],
                );
                let result = self.b.inst_results(call)[0];
                self.text_result(dst, result)
            }
            B::StrToUpper | B::StrToLower | B::StrTrim if count == 1 => {
                let transform = match kind {
                    B::StrToUpper => Transform::Upper,
                    B::StrToLower => Transform::Lower,
                    _ => Transform::Trim,
                };
                let op = self.b.ins().iconst(types::I32, transform as i64);
                let text = self.single(start)?;
                let id = self.result_layout()?;
                let layout = self.b.ins().iconst(types::I32, i64::from(id.0));
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.text_transform,
                    &[self.ctx, layout, text, op, site],
                );
                let result = self.b.inst_results(call)[0];
                self.text_result(dst, result)
            }
            B::StrRepeat if count == 2 => {
                let text = self.single(start)?;
                let count = self.single(start + 1)?;
                let layout = self.result_layout()?;
                if self.compiler.layouts.layout(layout).form != Form::Text {
                    return Err("string repeat needs a String result".to_owned());
                }
                let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
                let site = self.site();
                let call = self.b.ins().call(
                    self.runtime.text_repeat,
                    &[self.ctx, layout, text, count, site],
                );
                let result = self.b.inst_results(call)[0];
                self.text_result(dst, result)
            }
            _ => Err(format!(
                "no native string lowering for {kind:?} with {count} arguments"
            )),
        }
    }

    pub(super) fn range(&mut self, reg: Reg) -> Result<(Value, Value, Value), String> {
        let id = self.read_layout(reg)?;
        let layout = self.compiler.layouts.layout(id);
        let Form::Struct { declaration } = layout.form else {
            return Err("a slice needs a Range".to_owned());
        };
        if declaration != self.compiler.program.world.range || layout.fields.len() != 3 {
            return Err("a slice needs a Range".to_owned());
        }
        let offsets = layout
            .fields
            .iter()
            .map(|field| i32::try_from(field.offset).map_err(|_| "range field offset exceeds i32"))
            .collect::<Result<Vec<_>, _>>()?;
        let range = self.single(reg)?;
        Ok((
            self.b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), range, offsets[0]),
            self.b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), range, offsets[1]),
            self.b
                .ins()
                .load(types::I8, MemFlagsData::trusted(), range, offsets[2]),
        ))
    }

    fn text_result(&mut self, dst: Reg, result: Value) -> Result<(), String> {
        self.require_text_result(result);
        self.write(dst, &[result])
    }

    fn require_text_result(&mut self, result: Value) {
        let next = self.b.create_block();
        let failed = self.b.create_block();
        self.b.ins().brif(result, next, &[], failed, &[]);
        self.b.switch_to_block(failed);
        self.propagate();
        self.b.switch_to_block(next);
    }
}
