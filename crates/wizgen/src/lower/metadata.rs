use wizexec::compiled::abi::Close;
use wizexec::compiled::layouts::{Kind, Layout, Payload, Repr, Slot, Table};
use wizir::code::Shape;
use wizir::ids::Close as Target;
use wizir::numeric::{FloatKind, IntKind};
use wizir::run_world::RunWorld;

use super::layouts::{Field, Form, Layouts};

#[derive(Debug, Default)]
pub struct Metadata {
    layouts: Vec<Layout>,
    pub(super) closers: Vec<(u32, Target)>,
    payloads: Vec<Payload>,
    offsets: Vec<u32>,
    slots: Vec<Slot>,
}

impl Metadata {
    pub fn new(
        layouts: &Layouts,
        world: &RunWorld,
        mut resolve: impl FnMut(Target) -> Result<Close, String>,
    ) -> Result<Self, String> {
        let mut data = Self::unlinked(layouts, world)?;
        for &(index, target) in &data.closers {
            data.layouts[index as usize].close = Some(resolve(target)?);
        }
        Ok(data)
    }

    pub(super) fn unlinked(layouts: &Layouts, world: &RunWorld) -> Result<Self, String> {
        let mut data = Self::default();
        for entry in layouts.entries() {
            let first = index(data.payloads.len())?;
            let kind = match entry.form {
                Form::Scalar(_) => Kind::Scalar,
                Form::Text => {
                    data.payload(entry.object_size, &[], &[])?;
                    Kind::Text
                }
                Form::Sequence { element } => {
                    let (stride, _, counted) = layouts.value(element)?;
                    let shape = layouts.types().get(element).ok_or_else(|| {
                        format!("native metadata names unknown type {}", element.0)
                    })?;
                    let slot = Slot {
                        offset: 0,
                        repr: representation(shape)?,
                    };
                    data.payload(stride, if counted { &[0] } else { &[] }, &[slot])?;
                    Kind::Buffer
                }
                Form::Tuple | Form::Struct { .. } => {
                    if let Form::Struct { declaration } = entry.form
                        && let Some(close) = world.structs[declaration.0 as usize].close
                    {
                        data.closers.push((index(data.layouts.len())?, close));
                    }
                    let slots = fields(layouts, &entry.fields)?;
                    data.payload(entry.object_size, &entry.counted, &slots)?;
                    Kind::Block
                }
                Form::Enum { declaration } => {
                    for variant in &entry.variants {
                        let slots = fields(layouts, &variant.fields)?;
                        data.payload(variant.size, &variant.counted, &slots)?;
                    }
                    if declaration == world.desc {
                        Kind::Desc
                    } else {
                        Kind::Block
                    }
                }
            };
            data.layouts.push(Layout {
                kind,
                first,
                variants: index(data.payloads.len())? - first,
                close: None,
            });
        }
        Ok(data)
    }

    fn payload(&mut self, bytes: u32, offsets: &[u32], slots: &[Slot]) -> Result<(), String> {
        let first = index(self.offsets.len())?;
        self.offsets.extend_from_slice(offsets);
        let slot_start = index(self.slots.len())?;
        self.slots.extend_from_slice(slots);
        self.payloads.push(Payload {
            bytes,
            first,
            pointers: index(self.offsets.len())? - first,
            slot_start,
            slot_count: index(self.slots.len())? - slot_start,
        });
        Ok(())
    }

    pub fn table(&self) -> Table<'_> {
        Table {
            layouts: &self.layouts,
            payloads: &self.payloads,
            offsets: &self.offsets,
            slots: &self.slots,
        }
    }
}

fn fields(layouts: &Layouts, fields: &[Field]) -> Result<Vec<Slot>, String> {
    fields
        .iter()
        .map(|field| {
            let shape = layouts
                .types()
                .get(field.ty)
                .ok_or_else(|| format!("native metadata names unknown type {}", field.ty.0))?;
            Ok(Slot {
                offset: field.offset,
                repr: representation(shape)?,
            })
        })
        .collect()
}

pub(super) fn representation(shape: &Shape) -> Result<Repr, String> {
    Ok(match shape {
        Shape::Int => Repr::I64,
        Shape::Float => Repr::Float,
        Shape::Fixed(kind) => match kind {
            IntKind::I8 => Repr::I8,
            IntKind::I16 => Repr::I16,
            IntKind::I32 => Repr::I32,
            IntKind::I64 => Repr::I64,
            IntKind::I128 => Repr::I128,
            IntKind::U8 => Repr::U8,
            IntKind::U16 => Repr::U16,
            IntKind::U32 => Repr::U32,
            IntKind::U64 => Repr::U64,
            IntKind::U128 => Repr::U128,
        },
        Shape::Raw(FloatKind::F32) => Repr::F32,
        Shape::Raw(FloatKind::F64) => Repr::F64,
        Shape::Bool => Repr::Bool,
        Shape::Unit => Repr::Unit,
        Shape::Bytes | Shape::List(_) => Repr::Sequence,
        Shape::Str
        | Shape::Tuple(_)
        | Shape::Struct(..)
        | Shape::Enum(..)
        | Shape::Map(..)
        | Shape::Set(_)
        | Shape::Deque(_)
        | Shape::Heap(_)
        | Shape::Closure(..)
        | Shape::Callable(..)
        | Shape::Task(_)
        | Shape::Chan(_)
        | Shape::Param(_)
        | Shape::Dict(..) => Repr::Pointer,
        Shape::Never => return Err("native metadata cannot represent Never".to_owned()),
    })
}

fn index(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "native layout table exceeds u32".to_owned())
}
