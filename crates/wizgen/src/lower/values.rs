use cranelift::codegen::ir::{FuncRef, GlobalValueData, MemFlagsData};
use cranelift::module::{DataId, FuncId, Module};
use cranelift::prelude::FunctionBuilder;
use cranelift::prelude::{Block, InstBuilder, IntCC, Type as Machine, Value, Variable, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Mode, Op, Operand, Reg, Root, Type, TypeId};

use super::body::Emit;
use super::layouts::Form;
use super::signatures::parts;

impl<M: Module> Emit<'_, '_, '_, M> {
    // JIT code and data can be mapped more than 2 GiB apart. A pointer, unlike a call, cannot use a veneer.
    pub(super) fn function_address(&mut self, target: FuncId) -> Value {
        let function = self
            .compiler
            .module
            .declare_func_in_func(target, self.b.func);
        if matches!(self.compiler.placement, super::Placement::Independent) {
            self.b.func.dfg.ext_funcs[function].colocated = false;
        }
        self.b.ins().func_addr(types::I64, function)
    }

    pub(super) fn data_address(&mut self, target: DataId) -> Value {
        let data = self
            .compiler
            .module
            .declare_data_in_func(target, self.b.func);
        if matches!(self.compiler.placement, super::Placement::Independent)
            && let GlobalValueData::Symbol { colocated, .. } = &mut self.b.func.global_values[data]
        {
            *colocated = false;
        }
        self.b.ins().symbol_value(types::I64, data)
    }

    pub(super) fn static_value(
        &mut self,
        layout: LayoutId,
        literal: super::Static,
    ) -> Result<Value, String> {
        let data = self.compiler.data(layout, literal)?;
        let pointer = self.data_address(data);
        self.retain(pointer);
        Ok(pointer)
    }

    pub(super) fn empty_buffer(&mut self, layout: LayoutId) -> Result<Value, String> {
        self.static_value(layout, super::Static::Buffer)
    }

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
        if let Some(&cell) = self.cells.get(&reg) {
            self.store_element(cell.address, cell.layout, values)
                .expect("a cell has one verified representation");
            return;
        }
        for (i, &value) in values.iter().enumerate() {
            let ty = self.b.func.dfg.value_type(value);
            let var = self.variable(reg, i, ty);
            self.b.def_var(var, value);
        }
    }

    pub(super) fn read_as(&mut self, reg: Reg, ty: TypeId) -> Result<Vec<Value>, String> {
        if let Some(&cell) = self.cells.get(&reg) {
            return Ok(self.load_element(cell.address, cell.layout));
        }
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

    pub(super) fn parameter(&mut self, index: usize) -> Result<Type, String> {
        let guest = self.guest();
        self.compiler
            .layouts
            .resolve_type(guest.instance, guest.body.entry[index])
    }

    pub(super) fn bind(&mut self, entry: Block) -> Result<(), String> {
        for (pc, &op) in self.guest().body.code.iter().enumerate() {
            if let Some(ty) = self.typing.result(pc)
                && self.counted(ty)?
                && let Some(reg) = wizir::types::written(op, self.compiler.program.tables())
            {
                self.owners.reserve(reg);
            }
        }
        for &reg in &self.guest().body.cells {
            self.owners.reserve(reg);
        }
        self.reserve_shadows();
        let params = self.b.block_params(entry).to_vec();
        let mut next = 1 + usize::from(self.closure.is_some());
        for i in 0..self.guest().body.params.len() {
            let ty = self.parameter(i)?;
            let layout = self.compiler.layout(ty.id().ok_or("untyped parameter")?)?;
            let width = parts(self.compiler.layouts.layout(layout)).len();
            self.set(i as Reg, &params[next..next + width]);
            if self.counted(ty)? || self.closure.is_some() && self.counted_layout(layout) {
                self.own(i as Reg, params[next]);
            }
            next += width;
        }
        Ok(())
    }

    pub(super) fn take(&mut self, reg: Reg) -> Option<Value> {
        if let Some(&cell) = self.cells.get(&reg) {
            if !self.counted_layout(cell.layout) {
                return None;
            }
            let owner = self
                .b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), cell.address, 0);
            let zero = self.b.ins().iconst(types::I64, 0);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), zero, cell.address, 0);
            return Some(owner);
        }
        self.take_register(reg)
    }

    pub(super) fn write(&mut self, reg: Reg, values: &[Value]) -> Result<(), String> {
        let ty = self.typing.result(self.pc).ok_or("invalid native write")?;
        if self.cells.contains_key(&reg) || !self.typing.vacant(self.pc, reg) {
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
        self.release_pointer(pointer);
    }

    pub(super) fn release_pointer(&mut self, pointer: Value) {
        release(&mut self.b, self.ctx, self.runtime.free, pointer);
    }

    pub(super) fn construct(
        &mut self,
        dst: Reg,
        tag: u32,
        start: Reg,
        count: u32,
        mode: Mode,
    ) -> Result<(), String> {
        let layout = self.result_layout()?;
        let row = self.compiler.layouts.layout(layout);
        let (size, fields) = match row.form {
            Form::Enum { .. } => {
                let variant = row.variant(tag)?;
                (variant.size, variant.fields.clone())
            }
            Form::Struct { .. } | Form::Tuple => (row.object_size, row.fields.clone()),
            _ => return Err("constructor result is not a product".to_owned()),
        };
        if fields.len() != count as usize {
            return Err("wrong field count".to_owned());
        }
        if fields.is_empty() && matches!(row.form, Form::Enum { .. }) {
            let pointer = self.static_value(layout, super::Static::Variant(tag))?;
            return self.write(dst, &[pointer]);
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
            if field.counted && mode == Mode::Copy {
                self.retain(values[0]);
            }
            for (index, value) in values.into_iter().enumerate() {
                self.b.ins().store(
                    MemFlagsData::trusted(),
                    value,
                    pointer,
                    offset + 8 * index as i32,
                );
            }
            if mode == Mode::Move {
                self.take(reg);
            }
        }
        self.write(dst, &[pointer])
    }

    pub(super) fn some(&mut self, dst: Reg, source: Operand) -> Result<(), String> {
        let Root::Local(reg) = source.place.root else {
            return Err("captured option payload".to_owned());
        };
        if !source.has_empty_path() || source.mode == Mode::Borrow {
            return Err("option payload needs a local value".to_owned());
        }
        self.construct(dst, 0, reg, 1, source.mode)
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

    pub(super) fn unwrap_variant(
        &mut self,
        dst: Reg,
        source: Reg,
        fallback: bool,
    ) -> Result<(), String> {
        let input = self.read_layout(source)?;
        let output = self.result_layout()?;
        let object = self.single(source)?;
        let first = self.compiler.layouts.layout(input).variant(0)?;
        let [field] = first.fields.as_slice() else {
            return Err("unwrap requires one payload".to_owned());
        };
        let offset = field.offset;
        let ty = field.ty;
        if self.compiler.layout(ty)? != output {
            return Err("the unwrap payload does not match the result".to_owned());
        }

        let tag = self
            .b
            .ins()
            .load(types::I32, MemFlagsData::trusted(), object, abi::HEADER_TAG);
        let success = self.b.create_block();
        let other = self.b.create_block();
        self.b.ins().brif(tag, other, &[], success, &[]);
        self.b.switch_to_block(other);
        let join = if fallback {
            let done = self.b.create_block();
            let values = self.read(source + 1)?;
            for &value in &values {
                self.b
                    .append_block_param(done, self.b.func.dfg.value_type(value));
            }
            let args: Vec<_> = values.into_iter().map(Into::into).collect();
            self.b.ins().jump(done, &args);
            Some(done)
        } else {
            self.b.set_cold_block(other);
            let site = self.site();
            self.b
                .ins()
                .call(self.runtime.unwrap_failed, &[self.ctx, object, site]);
            self.propagate();
            None
        };

        self.b.switch_to_block(success);
        let address = self.b.ins().iadd_imm_s(object, i64::from(offset));
        let mut values = self.load_element(address, output);
        if let Some(done) = join {
            let args: Vec<_> = values.into_iter().map(Into::into).collect();
            self.b.ins().jump(done, &args);
            self.b.switch_to_block(done);
            values = self.b.block_params(done).to_vec();
        }
        if self.counted_layout(output) {
            self.retain(values[0]);
        }
        self.write(dst, &values)
    }

    pub(super) fn compare_text(&mut self, op: Op, dst: Reg, a: Reg, b: Reg) -> Result<(), String> {
        let (left, right) = (self.single(a)?, self.single(b)?);
        let call = self.b.ins().call(self.runtime.compare, &[left, right]);
        let ordering = self.b.inst_results(call)[0];
        let condition = super::arithmetic::integer_condition(op, false);
        let value = self.b.ins().icmp_imm_s(condition, ordering, 0);
        self.write(dst, &[value])
    }
}

fn release(b: &mut FunctionBuilder<'_>, ctx: Value, free_entry: FuncRef, pointer: Value) {
    let live = b.create_block();
    let free = b.create_block();
    let done = b.create_block();
    b.set_cold_block(free);
    b.ins().brif(pointer, live, &[], done, &[]);
    b.switch_to_block(live);
    let count = b.ins().load(
        types::I64,
        MemFlagsData::trusted(),
        pointer,
        abi::HEADER_COUNT,
    );
    let next = b.ins().iadd_imm_s(count, -1);
    b.ins()
        .store(MemFlagsData::trusted(), next, pointer, abi::HEADER_COUNT);
    b.ins().brif(next, done, &[], free, &[]);
    b.switch_to_block(free);
    b.ins().call(free_entry, &[ctx, pointer]);
    b.ins().jump(done, &[]);
    b.switch_to_block(done);
}
