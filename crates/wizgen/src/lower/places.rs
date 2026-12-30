use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizexec::compiled::stores::Probe;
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
    detach: bool,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    Copy,
    Inspect,
    Take,
    Replace,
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
                let field = layout.variant_field(tag, index)?;
                let actual =
                    self.b
                        .ins()
                        .load(types::I32, MemFlagsData::trusted(), object, abi::HEADER_TAG);
                let wrong = self
                    .b
                    .ins()
                    .icmp_imm_s(IntCC::NotEqual, actual, i64::from(tag));
                self.trap_if(wrong, abi::TrapKind::InvalidVariant);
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
        self.walk(
            place,
            path,
            if exclusive { Walk::Take } else { Walk::Inspect },
        )
    }

    fn walk(&mut self, place: Place, path: &[Proj], mode: Walk) -> Result<Target, String> {
        let exclusive = matches!(mode, Walk::Take | Walk::Replace);
        let mut target = self.root_target(place.root)?;
        let mut steps = path.iter();
        while let Some(&projection) = steps.next() {
            if exclusive && matches!(projection, Proj::Index(_)) {
                let source = target.backing();
                let values = self.load_target(source)?;
                self.reserve(source, &values, 0)?;
            }
            if let Proj::Key(key) = projection {
                let last = steps.as_slice().is_empty();
                let probe = match mode {
                    Walk::Copy => {
                        if steps.next() != Some(&Proj::Payload(0, 0)) {
                            return Err("expected the payload of a map lookup".to_owned());
                        }
                        Probe::Read
                    }
                    Walk::Inspect => Probe::Require,
                    Walk::Replace if last => Probe::Put,
                    Walk::Take | Walk::Replace => Probe::Mutate,
                };
                target = self.map_target(target, key, probe)?;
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
                        let detach = self.slice_needs_copy(element)?;
                        let (from, to, inclusive) = self.range(index)?;
                        let site = self.site();
                        let call = self.b.ins().call(
                            self.runtime.slice_len,
                            &[self.ctx, from, to, inclusive, values[2], site],
                        );
                        let len = self.b.inst_results(call)[0];
                        let invalid = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, len, 0);
                        let valid = self.b.create_block();
                        let failed = self.failure_block();
                        self.b.ins().brif(invalid, failed, &[], valid, &[]);
                        self.b.switch_to_block(valid);
                        let from = target
                            .window
                            .map_or(from, |window| self.b.ins().iadd(window.from, from));
                        target.window = Some(Window { from, len, detach });
                    } else {
                        let index = self.single(index)?;
                        let layout = self.compiler.layout(element)?;
                        let address = self.element_address(&values, layout, index)?;
                        if exclusive && steps.as_slice().is_empty() {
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
        if operand.mode != Mode::Copy {
            return self.assign(dst, operand);
        }
        if let [prefix @ .., Proj::Key(key)] = path.as_slice() {
            let target = self.walk(operand.place, prefix, Walk::Copy)?;
            return self.map_lookup(dst, target, *key, false);
        }
        let target = self.walk(operand.place, path, Walk::Copy)?;
        self.read_into(dst, target, Mode::Copy)
    }

    fn acquire(
        &mut self,
        source: Target,
        values: &mut [Value],
        moving: bool,
    ) -> Result<(), String> {
        if source.window.is_some_and(|window| window.detach) {
            let temporary = Target::register(super::body::TEMPORARY, source.layout);
            self.retain(values[0]);
            self.store_target(temporary, values)?;
            values.copy_from_slice(&self.reserve(temporary, values, 0)?);
            self.take(super::body::TEMPORARY);
        } else if moving {
            self.move_out(source, values[0]);
        } else {
            self.retain(values[0]);
        }
        Ok(())
    }

    pub(super) fn assign(&mut self, dst: Reg, operand: Operand) -> Result<(), String> {
        let result = self.result_layout()?;
        let counted = self.counted_layout(result);
        let mode = match operand.mode {
            Mode::Move if self.borrowed_root(operand.place.root) => Mode::Copy,
            mode => mode,
        };
        let target = self.project(operand.place, counted && mode == Mode::Move)?;
        self.read_into(dst, target, mode)
    }

    fn read_into(&mut self, dst: Reg, target: Target, mode: Mode) -> Result<(), String> {
        let mut values = self.load_target(target)?;
        let result = self.result_layout()?;
        if matches!(self.typing.result(self.pc), Some(Type::Owned(_)))
            && self.counted_layout(result)
            && mode != Mode::Borrow
        {
            self.acquire(target, &mut values, mode == Mode::Move)?;
        }
        self.write(dst, &values)
    }

    pub(super) fn replace(&mut self, target: Place, source: Operand) -> Result<(), String> {
        if let Place {
            root: Root::Local(dst),
            path: 0,
        } = target
        {
            return self.assign(dst, source);
        }
        let moving = source.mode == Mode::Move
            && !self.borrowed_root(source.place.root)
            && (source.place.root != target.root || !source.has_empty_path());
        let input = self.project(source.place, moving && !source.has_empty_path())?;
        let mut values = self.load_target(input)?;
        let path = &self.compiler.program.paths[target.path as usize];
        let target = self.walk(target, path, Walk::Replace)?;
        if let Some(window) = target.window {
            let failed = self.failure_block();
            self.splice(target.backing(), window, &values, failed)?;
            if moving {
                self.move_out(input, values[0]);
                self.release_pointer(values[0]);
            }
            return Ok(());
        }
        if self.counted_layout(target.layout) {
            self.acquire(input, &mut values, moving)?;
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
