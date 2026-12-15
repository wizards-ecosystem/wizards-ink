use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Mode, Operand, Place, Proj, Reg, Root, Type};

use super::body::Emit;
use super::layouts::{Field, Form};

#[derive(Clone, Copy)]
pub(super) struct Target {
    pub(super) location: Location,
    pub(super) layout: LayoutId,
    pub(super) window: Option<Window>,
}

#[derive(Clone, Copy)]
pub(super) struct Window {
    pub(super) from: Value,
    pub(super) len: Value,
}

impl Target {
    pub(super) fn register(reg: Reg, layout: LayoutId) -> Self {
        Self {
            location: Location::Register(reg),
            layout,
            window: None,
        }
    }

    pub(super) fn backing(self) -> Self {
        Self {
            window: None,
            ..self
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Location {
    Register(Reg),
    Memory(Value),
}

fn local(root: Root) -> Result<Reg, String> {
    match root {
        Root::Local(reg) => Ok(reg),
        Root::Capture(_) => Err("native capture storage is unavailable".to_owned()),
    }
}

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn check_index(&mut self, index: Value, len: Value) {
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, index, len);
        let valid = self.b.create_block();
        let invalid = self.b.create_block();
        self.b.ins().brif(inside, valid, &[], invalid, &[]);
        self.b.switch_to_block(invalid);
        let site = self.site();
        self.b
            .ins()
            .call(self.runtime.index_error, &[self.ctx, index, len, site]);
        self.propagate();
        self.b.switch_to_block(valid);
    }

    fn field(&mut self, object: Value, id: LayoutId, projection: Proj) -> Result<Field, String> {
        let layout = self.compiler.layouts.layout(id);
        match projection {
            Proj::Field(index) => Ok(layout.fields[index as usize]),
            Proj::Payload(tag, index) => {
                let field = layout.variants[tag as usize].fields[index as usize];
                let actual =
                    self.b
                        .ins()
                        .load(types::I32, MemFlagsData::trusted(), object, abi::HEADER_TAG);
                let wrong = self
                    .b
                    .ins()
                    .icmp_imm_s(IntCC::NotEqual, actual, i64::from(tag));
                self.invalid_if(wrong);
                Ok(field)
            }
            _ => Err(format!("unsupported projection {projection:?}")),
        }
    }

    fn separate(&mut self, value: Value) -> Value {
        let call = self.b.ins().call(self.runtime.separate, &[self.ctx, value]);
        let fresh = self.b.inst_results(call)[0];
        self.allocated(fresh);
        fresh
    }

    pub(super) fn project(&mut self, place: Place, exclusive: bool) -> Result<Target, String> {
        let path = &self.compiler.program.paths[place.path as usize];
        self.walk(place, path.len(), exclusive, false)
    }

    fn walk(
        &mut self,
        place: Place,
        length: usize,
        exclusive: bool,
        insert: bool,
    ) -> Result<Target, String> {
        let reg = local(place.root)?;
        let path = &self.compiler.program.paths[place.path as usize][..length];
        let mut target = Target::register(reg, self.read_layout(reg)?);
        for (step, &projection) in path.iter().enumerate() {
            if exclusive && matches!(projection, Proj::Index(_)) {
                let source = target.backing();
                let values = self.load_target(source)?;
                self.reserve(source, &values, 0)?;
            }
            if let Proj::Key(key) = projection {
                let last = step + 1 == length;
                target = self.map_target(
                    target,
                    key,
                    exclusive,
                    insert && last,
                    (exclusive && last).then_some(place),
                )?;
                continue;
            }
            let values = self.load_target(target)?;
            match projection {
                Proj::Index(index) | Proj::Slice(index) => {
                    let Form::Sequence { element } =
                        self.compiler.layouts.layout(target.layout).form
                    else {
                        return Err("sequence projection on a non-sequence".to_owned());
                    };
                    if matches!(projection, Proj::Slice(_)) {
                        self.check_slice_element(element)?;
                        let (from, to, inclusive) = self.range(index)?;
                        let site = self.site();
                        let call = self.b.ins().call(
                            self.runtime.slice_len,
                            &[self.ctx, from, to, inclusive, values[2], site],
                        );
                        let len = self.b.inst_results(call)[0];
                        let invalid = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, len, 0);
                        let valid = self.b.create_block();
                        let failed = self.plan(self.body.unwind[self.pc]);
                        self.b.ins().brif(invalid, failed, &[], valid, &[]);
                        self.b.switch_to_block(valid);
                        let from = target
                            .window
                            .map_or(from, |window| self.b.ins().iadd(window.from, from));
                        target.window = Some(Window { from, len });
                    } else {
                        let index = self.single(index)?;
                        let layout = self.compiler.layout(element)?;
                        let address = self.element_address(&values, layout, index)?;
                        if exclusive && step + 1 == path.len() {
                            let index = self.b.ins().iadd(values[1], index);
                            self.remember_index(place, target.location, values[0], index);
                        }
                        target = Target {
                            location: Location::Memory(address),
                            window: None,
                            layout,
                        };
                    }
                }
                _ => {
                    let [mut object] = values[..] else {
                        return Err("a field needs a block".to_owned());
                    };
                    let field = self.field(object, target.layout, projection)?;
                    if exclusive {
                        object = self.separate(object);
                        self.store_target(target, &[object])?;
                    }
                    let address = self.b.ins().iadd_imm_s(object, i64::from(field.offset));
                    target = Target {
                        location: Location::Memory(address),
                        window: None,
                        layout: self.compiler.layout(field.ty)?,
                    };
                }
            }
        }
        Ok(target)
    }

    pub(super) fn check_place(&mut self, root: Root, path: u32) -> Result<(), String> {
        if path != 0 {
            self.project(Place { root, path }, false)?;
        }
        Ok(())
    }

    pub(super) fn load_target(&mut self, target: Target) -> Result<Vec<Value>, String> {
        let mut values = match target.location {
            Location::Register(reg) => {
                self.read_as(reg, self.compiler.layouts.layout(target.layout).ty)?
            }
            Location::Memory(address) => self.load_element(address, target.layout),
        };
        if let Some(window) = target.window {
            values[1] = self.b.ins().iadd(values[1], window.from);
            values[2] = window.len;
        }
        Ok(values)
    }

    pub(super) fn store_target(&mut self, target: Target, values: &[Value]) -> Result<(), String> {
        if target.window.is_some() {
            return Err("a slice update must splice the backing sequence".to_owned());
        }
        match target.location {
            Location::Register(reg) => {
                self.set(reg, values);
                if self.counted_layout(target.layout) {
                    self.own(reg, values[0]);
                }
                Ok(())
            }
            Location::Memory(address) => self.store_element(address, target.layout, values),
        }
    }

    pub(super) fn move_out(&mut self, target: Target, owner: Value) {
        if target.window.is_some() {
            self.retain(owner);
            return;
        }
        match target.location {
            Location::Register(reg) => {
                self.take(reg);
            }
            Location::Memory(address) => {
                let empty = self.b.ins().iconst(types::I64, 0);
                self.b
                    .ins()
                    .store(MemFlagsData::trusted(), empty, address, 0);
            }
        }
    }

    pub(super) fn read_path(&mut self, dst: Reg, operand: Operand) -> Result<(), String> {
        let path = &self.compiler.program.paths[operand.place.path as usize];
        if operand.mode == Mode::Copy
            && let Some(index) = path.iter().position(|p| matches!(p, Proj::Key(_)))
        {
            let [Proj::Key(key)] = path[index..] else {
                return Err("unsupported projection through a map lookup result".to_owned());
            };
            let target = self.walk(operand.place, index, false, false)?;
            return self.map_lookup(dst, target, key, false);
        }
        self.assign(dst, operand)
    }

    pub(super) fn assign(&mut self, dst: Reg, operand: Operand) -> Result<(), String> {
        let reg = local(operand.place.root)?;
        let result = self.result_layout()?;
        let counted = self.counted_layout(result);
        let borrowed = matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_)));
        let moving = counted && operand.mode == Mode::Move && !borrowed;
        let target = self.project(operand.place, moving)?;
        let values = self.load_target(target)?;
        if moving {
            self.move_out(target, values[0]);
        } else if counted && operand.mode != Mode::Borrow {
            self.retain(values[0]);
        }
        self.write(dst, &values)
    }

    pub(super) fn replace(&mut self, target: Place, source: Operand) -> Result<(), String> {
        let reg = local(source.place.root)?;
        if !source.has_empty_path() || source.mode == Mode::Borrow || target.path == 0 {
            return Err("a projection update needs an owned local source".to_owned());
        }
        let values = self.read(reg)?;
        let destination = target.root;
        let length = self.compiler.program.paths[target.path as usize].len();
        let target = self.walk(target, length, true, true)?;
        if let Some(window) = target.window {
            let failed = self.plan(self.body.unwind[self.pc]);
            self.splice(target.backing(), window, &values, failed)?;
            if source.mode == Mode::Move && source.place.root != destination {
                self.release(reg);
            }
            return Ok(());
        }
        if self.counted_layout(target.layout) {
            if source.mode == Mode::Copy
                || matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_)))
            {
                self.retain(values[0]);
            } else {
                self.take(reg);
            }
            let previous = self.load_target(target)?;
            self.release_pointer(previous[0]);
        }
        self.store_target(target, &values)
    }

    pub(super) fn decompose(&mut self, dst: Reg, source: Operand) -> Result<(), String> {
        let reg = local(source.place.root)?;
        let original = self.read_layout(reg)?;
        let product = self.result_layout()?;
        let before = self.compiler.layouts.layout(original);
        let after = self.compiler.layouts.layout(product);
        if before.fields != after.fields || before.object_size != after.object_size {
            return Err("decomposition changed the physical fields".to_owned());
        }
        let object = self.single(reg)?;
        let object = self.separate(object);
        self.take(reg);
        let id = self.b.ins().iconst(types::I32, i64::from(product.0));
        self.b
            .ins()
            .store(MemFlagsData::trusted(), id, object, abi::HEADER_LAYOUT);
        self.write(dst, &[object])
    }
}
