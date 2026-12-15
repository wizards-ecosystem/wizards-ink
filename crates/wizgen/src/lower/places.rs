use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Value, types};
use wizexec::compiled::abi::{self, LayoutId};
use wizir::code::{Mode, Operand, Place, Proj, Reg, Root, Type};

use super::body::Emit;
use super::layouts::{Field, Form};
use super::signatures::parts;

#[derive(Clone, Copy)]
struct Address {
    object: Value,
    offset: i32,
    layout: LayoutId,
}

fn local(root: Root) -> Result<Reg, String> {
    match root {
        Root::Local(reg) => Ok(reg),
        Root::Capture(_) => Err("native capture storage is unavailable".to_owned()),
    }
}

impl<M: Module> Emit<'_, '_, '_, M> {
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

    fn address(&mut self, place: Place, exclusive: bool) -> Result<Address, String> {
        let reg = local(place.root)?;
        let path = &self.compiler.program.paths[place.path as usize];
        let mut layout = self.read_layout(reg)?;
        let mut object = self.single(reg)?;
        let mut parent: Option<Address> = None;
        for (index, &projection) in path.iter().enumerate() {
            let field = self.field(object, layout, projection)?;
            if exclusive {
                object = self.separate(object);
                if let Some(previous) = parent {
                    self.b.ins().store(
                        MemFlagsData::trusted(),
                        object,
                        previous.object,
                        previous.offset,
                    );
                } else {
                    self.set(reg, &[object]);
                    self.own(reg, object);
                }
            }
            let offset = i32::try_from(field.offset).map_err(|_| "field offset exceeds i32")?;
            layout = self.compiler.layout(field.ty)?;
            let address = Address {
                object,
                offset,
                layout,
            };
            if index + 1 == path.len() {
                return Ok(address);
            }
            parent = Some(address);
            object = self
                .b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), object, offset);
        }
        Err("a field needs a nonempty path".to_owned())
    }

    pub(super) fn check_place(&mut self, root: Root, path: u32) -> Result<(), String> {
        if path != 0 {
            self.address(Place { root, path }, false)?;
        }
        Ok(())
    }

    fn load_field(&mut self, address: Address) -> Vec<Value> {
        parts(self.compiler.layouts.layout(address.layout))
            .into_iter()
            .enumerate()
            .map(|(index, ty)| {
                self.b.ins().load(
                    ty,
                    MemFlagsData::trusted(),
                    address.object,
                    address.offset + 8 * index as i32,
                )
            })
            .collect()
    }

    pub(super) fn assign(&mut self, dst: Reg, operand: Operand) -> Result<(), String> {
        let reg = local(operand.place.root)?;
        let result = self.result_layout()?;
        let counted = !matches!(self.compiler.layouts.layout(result).form, Form::Scalar(_));
        let values = if operand.has_empty_path() {
            let values = self.read(reg)?;
            if operand.mode == Mode::Move {
                self.take(reg);
            }
            values
        } else {
            let borrowed = matches!(self.typing.before(self.pc, reg), Some(Type::Lent(_)));
            let moving = counted && operand.mode == Mode::Move;
            let address = self.address(operand.place, moving && !borrowed)?;
            let values = self.load_field(address);
            if moving {
                if borrowed {
                    self.retain(values[0]);
                } else {
                    let empty = self.b.ins().iconst(types::I64, 0);
                    self.b.ins().store(
                        MemFlagsData::trusted(),
                        empty,
                        address.object,
                        address.offset,
                    );
                }
            }
            values
        };
        if counted && operand.mode == Mode::Copy {
            self.retain(values[0]);
        }
        self.write(dst, &values)
    }

    pub(super) fn replace(&mut self, target: Place, source: Operand) -> Result<(), String> {
        let reg = local(source.place.root)?;
        if !source.has_empty_path() || source.mode == Mode::Borrow || target.path == 0 {
            return Err("a field update needs an owned local source and a field target".to_owned());
        }
        let values = self.read(reg)?;
        let address = self.address(target, true)?;
        let layout = self.compiler.layouts.layout(address.layout);
        if !matches!(layout.form, Form::Scalar(_)) {
            if source.mode == Mode::Copy {
                self.retain(values[0]);
            } else {
                self.take(reg);
            }
            let previous = self.b.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                address.object,
                address.offset,
            );
            self.release_pointer(previous);
        }
        for (i, value) in values.into_iter().enumerate() {
            self.b.ins().store(
                MemFlagsData::trusted(),
                value,
                address.object,
                address.offset + 8 * i as i32,
            );
        }
        Ok(())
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
