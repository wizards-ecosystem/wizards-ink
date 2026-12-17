use cranelift::codegen::ir::MemFlagsData;
use cranelift::module::Module;
use cranelift::prelude::{InstBuilder, IntCC, Type, Value, types};
use wizexec::compiled::abi;
use wizir::bytes::Endian;
use wizir::code::Reg;
use wizir::numeric::{FloatKind, Target as Number};

use super::body::Emit;
use super::places::Target as Place;

impl<M: Module> Emit<'_, '_, '_, M> {
    pub(super) fn read_number(
        &mut self,
        dst: Reg,
        start: Reg,
        number: Number,
        endian: Endian,
    ) -> Result<(), String> {
        let width = width(number)?;
        let sequence = self.sequence(start)?;
        let offset = self.single(start + 1)?;
        let inside = self.byte_window(offset, sequence[2], width);
        self.option_if(dst, inside, move |emit, option| {
            let address = emit.byte_address(sequence, offset);
            let values = emit.load_number(address, number, endian);
            let ty = emit.compiler.layouts.layout(option).variant_field(0, 0)?.ty;
            let element = emit.compiler.layout(ty)?;
            let (some, payload) = emit.some_storage(option)?;
            emit.store_element(payload, element, &values)?;
            Ok(some)
        })
    }

    pub(super) fn write_number(
        &mut self,
        start: Reg,
        target: Place,
        number: Number,
        endian: Endian,
        push: bool,
    ) -> Result<(), String> {
        let width = width(number)?;
        let values = self.read(start + if push { 1 } else { 2 })?;
        let sequence: [Value; 3] = self
            .load_target(target)?
            .try_into()
            .map_err(|_| "byte mutation needs a sequence")?;
        let offset = if push {
            sequence[2]
        } else {
            self.single(start + 1)?
        };
        if !push {
            let inside = self.byte_window(offset, sequence[2], width);
            let valid = self.b.create_block();
            let invalid = self.b.create_block();
            self.b.ins().brif(inside, valid, &[], invalid, &[]);
            self.b.switch_to_block(invalid);
            let width = self.b.ins().iconst(types::I32, i64::from(width));
            let site = self.site();
            self.b.ins().call(
                self.runtime.byte_error,
                &[self.ctx, offset, sequence[2], width, site],
            );
            self.propagate();
            self.b.switch_to_block(valid);
        }
        let sequence = self.reserve(target, &sequence, if push { width } else { 0 })?;
        let address = self.byte_address(sequence, offset);
        self.store_number(address, &values, number, endian)?;
        if push {
            let len = self.b.ins().iadd_imm_s(sequence[2], i64::from(width));
            self.resize(target, sequence, len)?;
        }
        Ok(())
    }

    fn byte_window(&mut self, offset: Value, len: Value, width: u32) -> Value {
        let nonnegative = self
            .b
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, offset, 0);
        let within = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, offset, len);
        let available = self.b.ins().isub(len, offset);
        let enough = self.b.ins().icmp_imm_s(
            IntCC::UnsignedGreaterThanOrEqual,
            available,
            i64::from(width),
        );
        let start = self.b.ins().band(nonnegative, within);
        self.b.ins().band(start, enough)
    }

    fn byte_address(&mut self, sequence: [Value; 3], offset: Value) -> Value {
        let index = self.b.ins().iadd(sequence[1], offset);
        let first = self
            .b
            .ins()
            .iadd_imm_s(sequence[0], i64::from(abi::BUFFER_ELEMENTS));
        self.b.ins().iadd(first, index)
    }

    fn load_number(&mut self, address: Value, number: Number, endian: Endian) -> Vec<Value> {
        let flags = MemFlagsData::new().with_notrap();
        if matches!(number, Number::Int(kind) if kind.bits() == 128) {
            let first = self.b.ins().load(types::I64, flags, address, 0);
            let second = self.b.ins().load(types::I64, flags, address, 8);
            return match endian {
                Endian::Little => vec![first, second],
                Endian::Big => vec![self.b.ins().bswap(second), self.b.ins().bswap(first)],
            };
        }
        let ty = word_type(number);
        let value = self.b.ins().load(ty, flags, address, 0);
        let value = if endian == Endian::Big && ty != types::I8 {
            self.b.ins().bswap(value)
        } else {
            value
        };
        let value = match number {
            Number::Raw(FloatKind::F32) => {
                self.b.ins().bitcast(types::F32, MemFlagsData::new(), value)
            }
            Number::Raw(FloatKind::F64) => {
                self.b.ins().bitcast(types::F64, MemFlagsData::new(), value)
            }
            _ => value,
        };
        vec![value]
    }

    fn store_number(
        &mut self,
        address: Value,
        values: &[Value],
        number: Number,
        endian: Endian,
    ) -> Result<(), String> {
        let flags = MemFlagsData::new().with_notrap();
        if matches!(number, Number::Int(kind) if kind.bits() == 128) {
            let [low, high] = values else {
                return Err("128-bit byte write needs two machine words".to_owned());
            };
            let (first, second) = match endian {
                Endian::Little => (*low, *high),
                Endian::Big => (self.b.ins().bswap(*high), self.b.ins().bswap(*low)),
            };
            self.b.ins().store(flags, first, address, 0);
            self.b.ins().store(flags, second, address, 8);
            return Ok(());
        }
        let [value] = values else {
            return Err("byte write needs one machine word".to_owned());
        };
        let value = match number {
            Number::Raw(FloatKind::F32) => {
                self.b
                    .ins()
                    .bitcast(types::I32, MemFlagsData::new(), *value)
            }
            Number::Raw(FloatKind::F64) => {
                self.b
                    .ins()
                    .bitcast(types::I64, MemFlagsData::new(), *value)
            }
            _ => *value,
        };
        let value = if endian == Endian::Big && word_type(number) != types::I8 {
            self.b.ins().bswap(value)
        } else {
            value
        };
        self.b.ins().store(flags, value, address, 0);
        Ok(())
    }
}

fn width(number: Number) -> Result<u32, String> {
    if number == Number::Float {
        return Err("finite Float has no byte encoding".to_owned());
    }
    Ok(wizir::bytes::width(number) as u32)
}

fn word_type(number: Number) -> Type {
    match width(number).expect("a byte-encoded number") {
        1 => types::I8,
        2 => types::I16,
        4 => types::I32,
        8 => types::I64,
        _ => unreachable!("128-bit words are handled separately"),
    }
}
