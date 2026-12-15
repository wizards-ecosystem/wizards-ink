use cranelift::codegen::ir::{MemFlagsData, StackSlotData, StackSlotKind};
use cranelift::module::Module;
use cranelift::prelude::{Block, InstBuilder, IntCC, Type as Machine, Value, Variable, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Mode, Op, Operand, Proj, Reg, Root, Type, TypeId};

use super::body::Emit;
use super::layouts::Form;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn read_layout(&mut self, reg: Reg) -> Result<LayoutId, String> {
        let ty = self
            .typing
            .before(self.pc, reg)
            .and_then(Type::id)
            .ok_or_else(|| format!("register {reg} has no readable type"))?;
        self.compiler.layout(ty)
    }

    pub(super) fn result_layout(&mut self) -> Result<LayoutId, String> {
        let ty = self
            .typing
            .result(self.pc)
            .and_then(Type::id)
            .ok_or("missing result type")?;
        self.compiler.layout(ty)
    }

    fn variable(&mut self, reg: Reg, i: usize, ty: Machine) -> Variable {
        *self
            .variables
            .entry((reg, i, ty))
            .or_insert_with(|| self.b.declare_var(ty))
    }

    pub(super) fn set(&mut self, reg: Reg, values: &[Value]) {
        for (i, &value) in values.iter().enumerate() {
            let ty = self.b.func.dfg.value_type(value);
            let var = self.variable(reg, i, ty);
            self.b.def_var(var, value);
        }
    }

    pub(super) fn read_as(&mut self, reg: Reg, ty: TypeId) -> Result<Vec<Value>, String> {
        let layout = self.compiler.layout(ty)?;
        Ok(parts(self.compiler.layouts.layout(layout))
            .into_iter()
            .enumerate()
            .map(|(i, ty)| {
                let var = self.variable(reg, i, ty);
                self.b.use_var(var)
            })
            .collect())
    }

    pub(super) fn read(&mut self, reg: Reg) -> Result<Vec<Value>, String> {
        let layout = self.read_layout(reg)?;
        self.read_as(reg, self.compiler.layouts.layout(layout).ty)
    }

    pub(super) fn single(&mut self, reg: Reg) -> Result<Value, String> {
        let values = self.read(reg)?;
        match values.as_slice() {
            [one] => Ok(*one),
            _ => Err(format!("expected one machine component in register {reg}")),
        }
    }

    fn counted(&mut self, ty: Type) -> Result<bool, String> {
        let Type::Owned(ty) = ty else {
            return Ok(false);
        };
        if matches!(
            self.compiler.layouts.types().get(ty),
            Some(wizir::code::Shape::Never)
        ) {
            return Ok(false);
        }
        let layout = self.compiler.layout(ty)?;
        Ok(!matches!(
            self.compiler.layouts.layout(layout).form,
            Form::Scalar(_)
        ))
    }

    pub(super) fn bind(&mut self, entry: Block) -> Result<(), String> {
        let empty = self.b.ins().iconst(types::I64, 0);
        for (pc, &op) in self.body.code.iter().enumerate() {
            if let Some(ty) = self.typing.result(pc)
                && self.counted(ty)?
                && let Some(reg) = wizir::types::written(op, self.compiler.program.tables())
            {
                self.own(reg, empty);
            }
        }
        let params = self.b.block_params(entry).to_vec();
        let mut next = 1;
        for i in 0..self.body.params.len() {
            let ty = self.body.entry[i];
            let layout = self.compiler.layout(ty.id().ok_or("untyped parameter")?)?;
            let width = parts(self.compiler.layouts.layout(layout)).len();
            self.set(i as Reg, &params[next..next + width]);
            if self.counted(ty)? {
                self.own(i as Reg, params[next]);
            }
            next += width;
        }
        Ok(())
    }

    pub(super) fn own(&mut self, reg: Reg, pointer: Value) {
        let variable = *self
            .owners
            .entry(reg)
            .or_insert_with(|| self.b.declare_var(types::I64));
        self.b.def_var(variable, pointer);
    }

    pub(super) fn take(&mut self, reg: Reg) -> Option<Value> {
        let variable = *self.owners.get(&reg)?;
        let pointer = self.b.use_var(variable);
        let empty = self.b.ins().iconst(types::I64, 0);
        self.b.def_var(variable, empty);
        Some(pointer)
    }

    pub(super) fn write(&mut self, reg: Reg, values: &[Value]) -> Result<(), String> {
        let ty = self.typing.result(self.pc).ok_or("invalid native write")?;
        if let Some(displaced) = self.typing.displaced(self.pc, reg)
            && self.counted(displaced)?
        {
            self.release(reg);
        }
        self.set(reg, values);
        if self.counted(ty)? {
            self.own(reg, values[0]);
        }
        Ok(())
    }

    pub(super) fn retain(&mut self, pointer: Value) {
        let count = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            pointer,
            abi::HEADER_COUNT,
        );
        let next = self.b.ins().iadd_imm_s(count, 1);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), next, pointer, abi::HEADER_COUNT);
    }

    pub(super) fn release(&mut self, reg: Reg) {
        let Some(pointer) = self.take(reg) else {
            return;
        };
        let live = self.b.create_block();
        let free = self.b.create_block();
        let done = self.b.create_block();
        self.b.ins().brif(pointer, live, &[], done, &[]);
        self.b.switch_to_block(live);
        let count = self.b.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            pointer,
            abi::HEADER_COUNT,
        );
        let next = self.b.ins().iadd_imm_s(count, -1);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), next, pointer, abi::HEADER_COUNT);
        self.b.ins().brif(next, done, &[], free, &[]);
        self.b.switch_to_block(free);
        self.b.ins().call(self.runtime.free, &[self.ctx, pointer]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
    }

    pub(super) fn assign(&mut self, dst: Reg, operand: Operand) -> Result<(), String> {
        let Root::Local(reg) = operand.place.root else {
            return Err("native capture read".to_owned());
        };
        let path = &self.compiler.program.paths[operand.place.path as usize];
        let mut values = self.read(reg)?;
        let mut layout = self.read_layout(reg)?;
        for projection in path {
            let object = values[0];
            let row = self.compiler.layouts.layout(layout);
            let field = match *projection {
                Proj::Field(index) => row.fields[index as usize],
                Proj::Payload(tag, index) => {
                    let field = row.variants[tag as usize].fields[index as usize];
                    let actual = self.b.ins().load(
                        types::I32,
                        MemFlagsData::trusted(),
                        object,
                        abi::HEADER_TAG,
                    );
                    let wrong = self
                        .b
                        .ins()
                        .icmp_imm_s(IntCC::NotEqual, actual, i64::from(tag));
                    self.invalid_if(wrong);
                    field
                }
                _ => return Err(format!("native path {projection:?}")),
            };
            layout = self.compiler.layout(field.ty)?;
            let offset = i32::try_from(field.offset).map_err(|_| "field offset exceeds i32")?;
            values = parts(self.compiler.layouts.layout(layout))
                .into_iter()
                .enumerate()
                .map(|(i, ty)| {
                    self.b
                        .ins()
                        .load(ty, MemFlagsData::trusted(), object, offset + 8 * i as i32)
                })
                .collect();
        }
        if !matches!(self.compiler.layouts.layout(layout).form, Form::Scalar(_)) {
            match operand.mode {
                Mode::Move if path.is_empty() => {
                    self.take(reg);
                }
                Mode::Move => {
                    return Err("moving a counted field needs an exclusive path".to_owned());
                }
                Mode::Copy => self.retain(values[0]),
                Mode::Borrow => (),
            }
        }
        self.write(dst, &values)
    }

    pub(super) fn construct(
        &mut self,
        dst: Reg,
        tag: u32,
        start: Reg,
        count: u32,
    ) -> Result<(), String> {
        let layout = self.result_layout()?;
        let row = self.compiler.layouts.layout(layout);
        let (size, fields) = match row.form {
            Form::Enum { .. } => {
                let variant = &row.variants[tag as usize];
                (variant.size, variant.fields.clone())
            }
            Form::Struct { .. } | Form::Tuple => (row.object_size, row.fields.clone()),
            _ => return Err("constructor result is not a product".to_owned()),
        };
        if fields.len() != count as usize {
            return Err("wrong field count".to_owned());
        }
        let id = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let bytes = self.b.ins().iconst(types::I64, i64::from(size));
        let call = self
            .b
            .ins()
            .call(self.runtime.alloc, &[self.ctx, id, bytes]);
        let pointer = self.b.inst_results(call)[0];
        self.allocated(pointer);
        let tag = self.b.ins().iconst(types::I32, i64::from(tag));
        self.b
            .ins()
            .store(MemFlagsData::trusted(), tag, pointer, abi::HEADER_TAG);
        for (i, field) in fields.iter().enumerate() {
            let reg = start + i as u32;
            let offset = i32::try_from(field.offset).map_err(|_| "field offset exceeds i32")?;
            let values = self.read(reg)?;
            for (index, value) in values.into_iter().enumerate() {
                self.b.ins().store(
                    MemFlagsData::trusted(),
                    value,
                    pointer,
                    offset + 8 * index as i32,
                );
            }
            self.take(reg);
        }
        self.write(dst, &[pointer])
    }

    pub(super) fn variant(&mut self, dst: Reg, source: Reg, tag: u32) -> Result<(), String> {
        let pointer = self.single(source)?;
        let actual = self.b.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            pointer,
            abi::HEADER_TAG,
        );
        let result = self
            .b
            .ins()
            .icmp_imm_s(IntCC::Equal, actual, i64::from(tag));
        self.write(dst, &[result])
    }

    pub(super) fn compare_text(&mut self, op: Op, dst: Reg, a: Reg, b: Reg) -> Result<(), String> {
        let (left, right) = (self.single(a)?, self.single(b)?);
        let call = self.b.ins().call(self.runtime.compare, &[left, right]);
        let ordering = self.b.inst_results(call)[0];
        let condition = super::arithmetic::integer_condition(op, false);
        let value = self.b.ins().icmp_imm_s(condition, ordering, 0);
        self.write(dst, &[value])
    }

    pub(super) fn concat(&mut self, dst: Reg, start: Reg, count: u32) -> Result<(), String> {
        let layout = self.result_layout()?;
        let bytes = count
            .max(1)
            .checked_mul(8)
            .ok_or("native text window too large")?;
        if bytes > i32::MAX as u32 {
            return Err("text window exceeds native offset range".to_owned());
        }
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            bytes,
            3,
        ));
        let array = self.b.ins().stack_addr(types::I64, slot, 0);
        for i in 0..count {
            let text = self.single(start + i)?;
            self.b
                .ins()
                .store(MemFlagsData::trusted(), text, array, (8 * i) as i32);
        }
        let layout = self.b.ins().iconst(types::I32, i64::from(layout.0));
        let count = self.b.ins().iconst(types::I64, i64::from(count));
        let call = self
            .b
            .ins()
            .call(self.runtime.concat, &[self.ctx, layout, array, count]);
        let pointer = self.b.inst_results(call)[0];
        self.allocated(pointer);
        self.write(dst, &[pointer])
    }
}
