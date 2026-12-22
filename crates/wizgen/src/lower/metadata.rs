use std::collections::BTreeMap;

use wizexec::compiled::abi::{CallbackEntry, Close, LayoutId};
use wizexec::compiled::layouts::{Kind, Layout, Payload, Repr, Slot, Table};
use wizexec::compiled::sites::{Name, Site};
use wizir::code::{Shape, TypeId};
use wizir::ids::Close as ResourceClose;
use wizir::language;
use wizir::numeric::{FloatKind, IntKind};
use wizir::prelude::DENIAL;
use wizir::run_world::RunWorld;

use super::layouts::{Field, Form, Layouts};

#[derive(Debug, Default)]
pub struct Metadata {
    layouts: Vec<Layout>,
    pub(super) closers: Vec<(u32, TypeId)>,
    pub(super) callbacks: Vec<u32>,
    payloads: Vec<Payload>,
    offsets: Vec<u32>,
    slots: Vec<Slot>,
    pub(super) sites: Vec<Site>,
    names: String,
    name_index: BTreeMap<String, Name>,
}

impl Metadata {
    pub fn new(
        layouts: &Layouts,
        world: &RunWorld,
        mut resolve: impl FnMut(TypeId) -> Result<Close, String>,
    ) -> Result<Self, String> {
        let mut data = Self::unlinked(layouts, world)?;
        for &(index, target) in &data.closers {
            data.layouts[index as usize].close = Some(resolve(target)?);
        }
        Ok(data)
    }

    pub(super) fn link_callbacks(&mut self, mut resolve: impl FnMut(u32) -> CallbackEntry) {
        for &index in &self.callbacks {
            self.layouts[index as usize].callback = Some(resolve(index));
        }
    }

    pub(super) fn unlinked(layouts: &Layouts, world: &RunWorld) -> Result<Self, String> {
        let mut data = Self::default();
        for entry in layouts.entries() {
            let first = index(data.payloads.len())?;
            let mut host_release = u32::MAX;
            let kind = match entry.form {
                Form::Scalar(_) => Kind::Scalar,
                Form::Erased => Kind::Erased,
                Form::Channel { .. } => {
                    data.payload(entry.object_size, &[], &[], Name::default())?;
                    Kind::Channel
                }
                Form::Fault => {
                    data.payload(entry.object_size, &[], &[], Name::default())?;
                    Kind::Fault
                }
                Form::Handle { declaration } => {
                    let info = world.structs.get(declaration.0 as usize).ok_or_else(|| {
                        format!("native metadata names unknown struct {}", declaration.0)
                    })?;
                    host_release = match info.close {
                        None => u32::MAX,
                        Some(ResourceClose::Fn(_)) => {
                            return Err(format!(
                                "native host handle {} requires a builtin close",
                                info.name
                            ));
                        }
                        Some(ResourceClose::Builtin(local)) => {
                            let builtin =
                                world.builtins.get(local.0 as usize).ok_or_else(|| {
                                    format!(
                                        "native host handle {} names an unknown close",
                                        info.name
                                    )
                                })?;
                            let global = builtin.id.0;
                            let row =
                                language::functions().get(global as usize).ok_or_else(|| {
                                    format!(
                                        "native host handle {} has an unknown release",
                                        info.name
                                    )
                                })?;
                            if !std::ptr::eq(row, builtin.row)
                                || row.name != "close"
                                || row.first_read
                                || row.first_inout
                            {
                                return Err(format!(
                                    "native host handle {} has an invalid release",
                                    info.name
                                ));
                            }
                            global
                        }
                    };
                    let name = data.intern_name(&info.name)?;
                    data.payload(entry.object_size, &[], &[], name)?;
                    Kind::Handle
                }
                Form::Task { result } => {
                    let slot = value_slot(layouts, result)?;
                    data.payload(entry.object_size, &entry.counted, &[slot], Name::default())?;
                    Kind::Task
                }
                Form::Bridge => {
                    data.callbacks.push(index(data.layouts.len())?);
                    data.payload(entry.object_size, &entry.counted, &[], Name::default())?;
                    Kind::Bridge
                }
                Form::Dictionary => {
                    data.payload(entry.object_size, &entry.counted, &[], Name::default())?;
                    Kind::Dictionary
                }
                Form::Boxed => {
                    let slots = data.fields(layouts, &entry.fields, &[])?;
                    data.payload(entry.object_size, &entry.counted, &slots, Name::default())?;
                    Kind::Boxed
                }
                Form::Text => {
                    data.payload(entry.object_size, &[], &[], Name::default())?;
                    Kind::Text
                }
                Form::Sequence { element } => {
                    let (stride, _, counted) = layouts.value(element)?;
                    let shape = layouts.types().get(element).ok_or_else(|| {
                        format!("native metadata names unknown type {}", element.0)
                    })?;
                    let slot = Slot {
                        layout: layouts.defined(element).unwrap_or(LayoutId::ABSENT),
                        offset: 0,
                        repr: representation(shape)?,
                        label: Name::default(),
                    };
                    data.payload(
                        stride,
                        if counted { &[0] } else { &[] },
                        &[slot],
                        Name::default(),
                    )?;
                    if matches!(layouts.types().get(entry.ty), Some(Shape::Bytes)) {
                        Kind::Bytes
                    } else {
                        Kind::Buffer
                    }
                }
                Form::Callable | Form::Environment => {
                    let id = LayoutId(index(data.layouts.len())?);
                    let name = data.intern_name(layouts.reference_name(id).unwrap_or("fn(..)"))?;
                    let mut slots = Vec::new();
                    if entry.form == Form::Callable
                        && layouts.has_callback(entry.ty)
                        && layouts.defined(entry.ty) == Some(id)
                    {
                        let signature = layouts
                            .types()
                            .get(entry.ty)
                            .ok_or("native callback type is missing")?;
                        let (Shape::Callable(params, result) | Shape::Closure(params, result)) =
                            signature
                        else {
                            return Err("native callback has no callable signature".to_owned());
                        };
                        for &ty in params.iter().chain(std::iter::once(result)) {
                            slots.push(value_slot(layouts, ty)?);
                        }
                        data.callbacks.push(id.0);
                    }
                    data.payload(entry.object_size, &entry.counted, &slots, name)?;
                    Kind::Callable
                }
                Form::Cell | Form::Tuple | Form::Store(_) => {
                    let slots = data.fields(layouts, &entry.fields, &[])?;
                    data.payload(entry.object_size, &entry.counted, &slots, Name::default())?;
                    if let Form::Store(kind) = entry.form {
                        kind
                    } else {
                        Kind::Block
                    }
                }
                Form::Struct { declaration } => {
                    let info = world.structs.get(declaration.0 as usize).ok_or_else(|| {
                        format!("native metadata names unknown struct {}", declaration.0)
                    })?;
                    if info.close.is_some() {
                        data.closers.push((index(data.layouts.len())?, entry.ty));
                    }
                    let name = data.intern_name(&info.name)?;
                    let slots = data.fields(layouts, &entry.fields, &info.fields)?;
                    data.payload(entry.object_size, &entry.counted, &slots, name)?;
                    if declaration == DENIAL {
                        Kind::Denial
                    } else if world
                        .domains
                        .is_some_and(|domain| domain.arena == declaration)
                    {
                        Kind::Arena
                    } else if world
                        .domains
                        .is_some_and(|domain| domain.graph == declaration)
                    {
                        Kind::Graph
                    } else {
                        Kind::Block
                    }
                }
                Form::Enum { declaration } => {
                    let info = world.enums.get(declaration.0 as usize).ok_or_else(|| {
                        format!("native metadata names unknown enum {}", declaration.0)
                    })?;
                    data.intern_name(&info.name)?;
                    for (index, variant) in entry.variants.iter().enumerate() {
                        let name = data.intern_name(&info.variants[index])?;
                        let Some(variant) = variant else {
                            data.payload(Payload::UNINHABITED_BYTES, &[], &[], name)?;
                            continue;
                        };
                        let slots = data.fields(
                            layouts,
                            &variant.fields,
                            info.variant_labels(index as u32),
                        )?;
                        data.payload(variant.size, &variant.counted, &slots, name)?;
                    }
                    if declaration == world.desc {
                        Kind::Desc
                    } else {
                        Kind::Variant
                    }
                }
            };
            let repr = match entry.form {
                Form::Cell | Form::Environment | Form::Boxed => Repr::Pointer,
                _ => representation(
                    layouts
                        .types()
                        .get(entry.ty)
                        .ok_or("native layout has no type")?,
                )?,
            };
            data.layouts.push(Layout {
                repr,
                boxed: layouts.box_layout(entry.ty).unwrap_or(LayoutId::ABSENT),
                bridge: layouts.bridge_layout(entry.ty).unwrap_or(LayoutId::ABSENT),
                kind,
                first,
                variants: index(data.payloads.len())? - first,
                nominal: match entry.form {
                    Form::Struct { declaration } | Form::Handle { declaration } => declaration.0,
                    Form::Enum { declaration } => declaration.0,
                    _ => u32::MAX,
                },
                host_release,
                close: None,
                callback: None,
            });
        }
        Ok(data)
    }

    fn payload(
        &mut self,
        bytes: u32,
        offsets: &[u32],
        slots: &[Slot],
        name: Name,
    ) -> Result<(), String> {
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
            name,
        });
        Ok(())
    }

    pub fn table(&self) -> Table<'_> {
        Table {
            layouts: &self.layouts,
            payloads: &self.payloads,
            offsets: &self.offsets,
            slots: &self.slots,
            names: &self.names,
            sites: &self.sites,
        }
    }

    pub(super) fn intern_name(&mut self, text: &str) -> Result<Name, String> {
        if let Some(&name) = self.name_index.get(text) {
            return Ok(name);
        }
        let offset = u32::try_from(self.names.len()).map_err(|_| "native names exceed 4 GiB")?;
        let len = u32::try_from(text.len()).map_err(|_| "native name exceeds 4 GiB")?;
        offset.checked_add(len).ok_or("native names exceed 4 GiB")?;
        self.names.push_str(text);
        let name = Name { offset, len };
        self.name_index.insert(text.to_owned(), name);
        Ok(name)
    }

    fn fields(
        &mut self,
        layouts: &Layouts,
        fields: &[Field],
        labels: &[String],
    ) -> Result<Vec<Slot>, String> {
        fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let shape = layouts
                    .types()
                    .get(field.ty)
                    .ok_or_else(|| format!("native metadata names unknown type {}", field.ty.0))?;
                Ok(Slot {
                    layout: layouts.defined(field.ty).unwrap_or(LayoutId::ABSENT),
                    offset: field.offset,
                    repr: representation(shape)?,
                    label: labels
                        .get(index)
                        .map_or(Ok(Name::default()), |name| self.intern_name(name))?,
                })
            })
            .collect()
    }
}

/// A value of `ty` on its own. No value of Never exists, so it has no layout.
fn value_slot(layouts: &Layouts, ty: TypeId) -> Result<Slot, String> {
    let shape = layouts
        .types()
        .get(ty)
        .ok_or_else(|| format!("native metadata names unknown type {}", ty.0))?;
    Ok(Slot {
        layout: layouts.defined(ty).unwrap_or(LayoutId::ABSENT),
        offset: 0,
        repr: if *shape == Shape::Never {
            Repr::Unit
        } else {
            representation(shape)?
        },
        label: Name::default(),
    })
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
