use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, Value, types};
use wizexec::compiled::text::Transform;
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
        match kind {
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
        let next = self.b.create_block();
        let failed = self.b.create_block();
        self.b.ins().brif(result, next, &[], failed, &[]);
        self.b.switch_to_block(failed);
        self.propagate();
        self.b.switch_to_block(next);
        self.write(dst, &[result])
    }
}
