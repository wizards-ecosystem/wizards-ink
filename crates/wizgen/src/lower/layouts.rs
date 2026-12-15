//! Static layouts for the compiled ABI.
//!
//! A layout describes one concrete WIR-M type without defining the layouts it mentions.  Field
//! and sequence element `TypeId`s therefore keep recursive declarations finite; callers define
//! those entries only when their own code needs them.

use std::collections::HashMap;
use std::mem::{align_of, size_of};

use wizexec::compiled::abi::{Buffer, Header, LayoutId, Sequence, Text};
use wizexec::compiled::layouts::Kind;
use wizir::code::{Binding, Shape, TypeId, Types};
use wizir::ids::{EnumId, StructId};
use wizir::numeric::{FloatKind, IntKind};
use wizir::run_world::RunWorld;

const POINTER_SIZE: u32 = size_of::<*mut ()>() as u32;
const POINTER_ALIGN: u32 = align_of::<*mut ()>() as u32;

/// The scalar bits a layout stores inline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scalar {
    Int,
    Float,
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
}

/// The ABI form of a type's value and, when it has one, its fixed object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    Scalar(Scalar),
    Text,
    Sequence { element: TypeId },
    Store(Kind),
    Tuple,
    Struct { declaration: StructId },
    Enum { declaration: EnumId },
}

/// One inline payload field. `counted` means the field starts with a counted pointer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Field {
    pub offset: u32,
    pub ty: TypeId,
    pub size: u32,
    pub align: u32,
    pub counted: bool,
}

/// One enum tag's payload map. Its offsets and count map begin after the common header.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Variant {
    pub size: u32,
    pub align: u32,
    pub fields: Vec<Field>,
    pub counted: Vec<u32>,
}

/// A concrete value form and the fixed part of the object it names.
///
/// `value_size` and `value_align` are for registers, fields and sequence elements. `object_size`
/// and `object_align` describe one entry for a store. Otherwise they include [`Header`] for a fixed object (or a [`Buffer`]'s fixed prefix).
/// `counted` holds direct counted-pointer offsets for non-enum objects; enum offsets live on their
/// respective [`Variant`]s.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Layout {
    pub ty: TypeId,
    pub form: Form,
    pub value_size: u32,
    pub value_align: u32,
    pub object_size: u32,
    pub object_align: u32,
    pub fields: Vec<Field>,
    pub variants: Vec<Variant>,
    pub counted: Vec<u32>,
}

/// Lazy, first-request-ordered layouts for one checked type table.
#[derive(Clone, Debug)]
pub struct Layouts {
    types: Types,
    by_type: HashMap<TypeId, LayoutId>,
    entries: Vec<Layout>,
}

impl Layouts {
    pub fn new(types: Types) -> Self {
        Self {
            types,
            by_type: HashMap::new(),
            entries: Vec::new(),
        }
    }

    /// Defines `ty` once, without recursively defining its field or element layouts.
    pub fn define(&mut self, world: &RunWorld, ty: TypeId) -> Result<LayoutId, String> {
        if let Some(&id) = self.by_type.get(&ty) {
            return Ok(id);
        }
        let id =
            LayoutId(u32::try_from(self.entries.len()).map_err(|_| "too many native layouts")?);
        let layout = self.plan(world, ty)?;
        self.by_type.insert(ty, id);
        self.entries.push(layout);
        Ok(id)
    }

    pub fn layout(&self, id: LayoutId) -> &Layout {
        &self.entries[id.0 as usize]
    }

    pub fn entries(&self) -> &[Layout] {
        &self.entries
    }

    pub fn types(&self) -> &Types {
        &self.types
    }

    fn plan(&mut self, world: &RunWorld, ty: TypeId) -> Result<Layout, String> {
        let shape = self
            .types
            .get(ty)
            .cloned()
            .ok_or_else(|| format!("native layout names unknown type {}", ty.0))?;
        match shape {
            Shape::Int => Ok(Self::scalar(ty, Scalar::Int)),
            Shape::Float => Ok(Self::scalar(ty, Scalar::Float)),
            Shape::Fixed(kind) => Ok(Self::scalar(ty, Scalar::Fixed(kind))),
            Shape::Raw(kind) => Ok(Self::scalar(ty, Scalar::Raw(kind))),
            Shape::Bool => Ok(Self::scalar(ty, Scalar::Bool)),
            Shape::Unit => Ok(Self::scalar(ty, Scalar::Unit)),
            Shape::Str => Ok(Layout {
                ty,
                form: Form::Text,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size_of::<Text>() as u32,
                object_align: align_of::<Text>() as u32,
                fields: Vec::new(),
                variants: Vec::new(),
                counted: Vec::new(),
            }),
            Shape::Bytes => {
                let byte = self.types.intern(Shape::Fixed(IntKind::U8));
                Ok(Self::sequence(ty, byte))
            }
            Shape::List(element) => Ok(Self::sequence(ty, element)),
            Shape::Map(key, value) => self.store(ty, Kind::Map, vec![key, value]),
            Shape::Set(key) => self.store(ty, Kind::Set, vec![key]),
            Shape::Deque(element) => self.store(ty, Kind::Deque, vec![element]),
            Shape::Heap(element) => self.store(ty, Kind::Heap, vec![element]),
            Shape::Tuple(fields) if !fields.is_empty() => {
                let (fields, size, align, counted) = self.fields(fields)?;
                Ok(Layout {
                    ty,
                    form: Form::Tuple,
                    value_size: POINTER_SIZE,
                    value_align: POINTER_ALIGN,
                    object_size: size,
                    object_align: align,
                    fields,
                    variants: Vec::new(),
                    counted,
                })
            }
            Shape::Struct(declaration, arguments) => {
                let info = world.structs.get(declaration.0 as usize).ok_or_else(|| {
                    format!("native layout names unknown struct {}", declaration.0)
                })?;
                if !self.types.rep(ty).is_block() {
                    return Err(format!(
                        "native layout refuses builtin host object {}",
                        info.name
                    ));
                }
                if arguments.len() != info.generics as usize {
                    return Err(format!(
                        "native layout has wrong arguments for struct {}",
                        info.name
                    ));
                }
                let binding = Binding::of(&arguments);
                let fields = self.instantiate_all(&info.field_types, &binding, &info.name)?;
                let (fields, size, align, counted) = self.fields(fields)?;
                Ok(Layout {
                    ty,
                    form: Form::Struct { declaration },
                    value_size: POINTER_SIZE,
                    value_align: POINTER_ALIGN,
                    object_size: size,
                    object_align: align,
                    fields,
                    variants: Vec::new(),
                    counted,
                })
            }
            Shape::Enum(declaration, arguments) => {
                let info = world
                    .enums
                    .get(declaration.0 as usize)
                    .ok_or_else(|| format!("native layout names unknown enum {}", declaration.0))?;
                if arguments.len() != info.generics as usize {
                    return Err(format!(
                        "native layout has wrong arguments for enum {}",
                        info.name
                    ));
                }
                let binding = Binding::of(&arguments);
                let mut object_size = size_of::<Header>() as u32;
                let mut object_align = align_of::<Header>() as u32;
                let mut variants = Vec::with_capacity(info.payloads.len());
                for payload in &info.payloads {
                    let payload = self.instantiate_all(payload, &binding, &info.name)?;
                    let (fields, size, align, counted) = self.fields(payload)?;
                    object_size = object_size.max(size);
                    object_align = object_align.max(align);
                    variants.push(Variant {
                        size,
                        align,
                        fields,
                        counted,
                    });
                }
                Ok(Layout {
                    ty,
                    form: Form::Enum { declaration },
                    value_size: POINTER_SIZE,
                    value_align: POINTER_ALIGN,
                    object_size,
                    object_align,
                    fields: Vec::new(),
                    variants,
                    counted: Vec::new(),
                })
            }
            Shape::Tuple(_) => Err("native layout refuses an empty tuple; use Unit".to_owned()),
            Shape::Never
            | Shape::Closure(..)
            | Shape::Callable(..)
            | Shape::Task(_)
            | Shape::Chan(_)
            | Shape::Param(_)
            | Shape::Dict(..) => Err(format!("native layout refuses unsupported shape {shape:?}")),
        }
    }

    fn scalar(ty: TypeId, scalar: Scalar) -> Layout {
        let (value_size, value_align) = scalar_size(scalar);
        Layout {
            ty,
            form: Form::Scalar(scalar),
            value_size,
            value_align,
            object_size: 0,
            object_align: 1,
            fields: Vec::new(),
            variants: Vec::new(),
            counted: Vec::new(),
        }
    }

    fn sequence(ty: TypeId, element: TypeId) -> Layout {
        Layout {
            ty,
            form: Form::Sequence { element },
            value_size: size_of::<Sequence>() as u32,
            value_align: align_of::<Sequence>() as u32,
            object_size: size_of::<Buffer>() as u32,
            object_align: align_of::<Buffer>() as u32,
            fields: Vec::new(),
            variants: Vec::new(),
            counted: vec![0],
        }
    }

    fn instantiate_all(
        &mut self,
        templates: &[TypeId],
        binding: &Binding,
        name: &str,
    ) -> Result<Vec<TypeId>, String> {
        templates
            .iter()
            .map(|&template| {
                self.types
                    .instantiate(template, binding)
                    .ok_or_else(|| format!("native layout leaves a type free in {name}"))
            })
            .collect()
    }

    fn fields(&self, types: Vec<TypeId>) -> Result<(Vec<Field>, u32, u32, Vec<u32>), String> {
        self.pack(
            types,
            size_of::<Header>() as u32,
            align_of::<Header>() as u32,
        )
    }

    fn store(&self, ty: TypeId, kind: Kind, types: Vec<TypeId>) -> Result<Layout, String> {
        let (fields, stride, align, counted) = self.pack(types, 0, 1)?;
        Ok(Layout {
            ty,
            form: Form::Store(kind),
            value_size: POINTER_SIZE,
            value_align: POINTER_ALIGN,
            object_size: stride,
            object_align: align,
            fields,
            variants: Vec::new(),
            counted,
        })
    }

    fn pack(
        &self,
        types: Vec<TypeId>,
        mut offset: u32,
        mut align: u32,
    ) -> Result<(Vec<Field>, u32, u32, Vec<u32>), String> {
        let mut fields = Vec::with_capacity(types.len());
        let mut counted = Vec::new();
        for ty in types {
            let (size, field_align, is_counted) = self.value(ty)?;
            offset = align_up(offset, field_align)?;
            if is_counted {
                counted.push(offset);
            }
            fields.push(Field {
                offset,
                ty,
                size,
                align: field_align,
                counted: is_counted,
            });
            offset = offset
                .checked_add(size)
                .ok_or_else(|| "native object layout exceeds u32".to_owned())?;
            align = align.max(field_align);
        }
        Ok((fields, align_up(offset, align)?, align, counted))
    }

    pub(super) fn value(&self, ty: TypeId) -> Result<(u32, u32, bool), String> {
        let shape = self
            .types
            .get(ty)
            .ok_or_else(|| format!("native layout names unknown type {}", ty.0))?;
        match shape {
            Shape::Int | Shape::Float | Shape::Raw(FloatKind::F64) => Ok((8, 8, false)),
            Shape::Fixed(kind) => Ok(integer_size(*kind)),
            Shape::Raw(FloatKind::F32) => Ok((4, 4, false)),
            Shape::Bool => Ok((1, 1, false)),
            Shape::Unit => Ok((0, 1, false)),
            Shape::Tuple(fields) if fields.is_empty() => {
                Err("native layout refuses an empty tuple; use Unit".to_owned())
            }
            Shape::Map(..)
            | Shape::Set(_)
            | Shape::Deque(_)
            | Shape::Heap(_)
            | Shape::Str
            | Shape::Tuple(_)
            | Shape::Struct(..)
            | Shape::Enum(..) => {
                if matches!(shape, Shape::Struct(..)) && !self.types.rep(ty).is_block() {
                    return Err(format!("native layout refuses builtin host object {ty:?}"));
                }
                Ok((POINTER_SIZE, POINTER_ALIGN, true))
            }
            Shape::Bytes | Shape::List(_) => Ok((
                size_of::<Sequence>() as u32,
                align_of::<Sequence>() as u32,
                true,
            )),
            Shape::Never
            | Shape::Closure(..)
            | Shape::Callable(..)
            | Shape::Task(_)
            | Shape::Chan(_)
            | Shape::Param(_)
            | Shape::Dict(..) => Err(format!(
                "native layout refuses unsupported field shape {shape:?}"
            )),
        }
    }
}

fn scalar_size(scalar: Scalar) -> (u32, u32) {
    match scalar {
        Scalar::Int | Scalar::Float | Scalar::Raw(FloatKind::F64) => (8, 8),
        Scalar::Fixed(kind) => {
            let (size, align, _) = integer_size(kind);
            (size, align)
        }
        Scalar::Raw(FloatKind::F32) => (4, 4),
        Scalar::Bool => (1, 1),
        Scalar::Unit => (0, 1),
    }
}

fn integer_size(kind: IntKind) -> (u32, u32, bool) {
    let size = kind.bits() / 8;
    (size, if size == 16 { 8 } else { size }, false)
}

fn align_up(offset: u32, align: u32) -> Result<u32, String> {
    let remainder = offset % align;
    if remainder == 0 {
        Ok(offset)
    } else {
        offset
            .checked_add(align - remainder)
            .ok_or_else(|| "native object layout exceeds u32".to_owned())
    }
}
