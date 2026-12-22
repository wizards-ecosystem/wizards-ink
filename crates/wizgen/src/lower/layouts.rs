//! Static layouts for the compiled ABI.
//!
//! A layout describes one concrete WIR-M type without defining the layouts it mentions.  Field
//! and sequence element `TypeId`s therefore keep recursive declarations finite; callers define
//! those entries only when their own code needs them.

use std::collections::{HashMap, HashSet};
use std::mem::{align_of, size_of};

use super::Instance;
use wizexec::compiled::abi::{
    self, Bridge, Buffer, Closure, Header, LayoutId, Sequence, Task as TaskObject, Text,
};
use wizexec::compiled::layouts::Kind;
use wizir::code::{
    Binding, CaptureStorage, MAX_TYPE_DEPTH, Program, Rep, Shape, Type, TypeId, Types,
};
use wizir::ids::{EnumId, StructId};
use wizir::numeric::{FloatKind, IntKind};
use wizir::prelude::FAULT;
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
    Callable,
    Bridge,
    Environment,
    Cell,
    Erased,
    Boxed,
    Dictionary,
    Task { result: TypeId },
    Channel { element: TypeId },
    Fault,
    Handle { declaration: StructId },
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
    pub variants: Vec<Option<Variant>>,
    pub counted: Vec<u32>,
}

impl Layout {
    pub(super) fn variant(&self, tag: u32) -> Result<&Variant, String> {
        self.variants
            .get(tag as usize)
            .ok_or_else(|| format!("native layout has no variant {tag}"))?
            .as_ref()
            .ok_or_else(|| format!("native layout variant {tag} is uninhabited"))
    }

    pub(super) fn variant_field(&self, tag: u32, index: u32) -> Result<Field, String> {
        self.variant(tag)?
            .fields
            .get(index as usize)
            .copied()
            .ok_or_else(|| format!("native layout variant {tag} has no field {index}"))
    }
}

/// Lazy, first-request-ordered layouts for one checked type table.
#[derive(Clone, Debug)]
pub struct Layouts {
    types: Types,
    by_type: HashMap<TypeId, LayoutId>,
    by_environment: HashMap<Instance, LayoutId>,
    receivers: HashMap<TypeId, Binding>,
    substitutions: HashMap<(TypeId, TypeId), TypeId>,
    by_cell: HashMap<TypeId, LayoutId>,
    by_boxed: HashMap<TypeId, LayoutId>,
    by_bridge: HashMap<TypeId, LayoutId>,
    by_dictionary: HashMap<(TypeId, u32), LayoutId>,
    callback_types: HashSet<TypeId>,
    entries: Vec<Layout>,
    reference_names: Vec<Option<String>>,
}

impl Layouts {
    pub fn new(types: Types) -> Self {
        Self {
            types,
            by_type: HashMap::new(),
            by_environment: HashMap::new(),
            receivers: HashMap::new(),
            substitutions: HashMap::new(),
            by_cell: HashMap::new(),
            by_boxed: HashMap::new(),
            by_bridge: HashMap::new(),
            by_dictionary: HashMap::new(),
            callback_types: HashSet::new(),
            entries: Vec::new(),
            reference_names: Vec::new(),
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
        self.reference_names.push(None);
        Ok(id)
    }

    pub(super) fn environment(
        &mut self,
        program: &Program,
        instance: Instance,
    ) -> Result<LayoutId, String> {
        let id = instance.body;
        if let Some(&layout) = self.by_environment.get(&instance) {
            return Ok(layout);
        }
        let body = program
            .bodies
            .get(id.0 as usize)
            .ok_or_else(|| format!("native environment names unknown body {}", id.0))?;
        let params = (0..body.params.len())
            .map(|index| {
                let ty = body
                    .entry
                    .get(index)
                    .copied()
                    .and_then(wizir::code::Type::id)
                    .ok_or_else(|| format!("native body parameter {index} has no entry type"))?;
                self.resolve(instance, ty)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let result = self.resolve(instance, body.result)?;
        let ty = self.types.intern(Shape::Closure(params, result));
        let captures = body
            .captures
            .iter()
            .map(|capture| {
                Ok::<_, String>((
                    self.resolve(instance, capture.ty)?,
                    capture.storage == CaptureStorage::Cell,
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (fields, size, align, counted) = self.pack_with(
            captures,
            size_of::<Closure>() as u32,
            align_of::<Closure>() as u32,
        )?;
        let layout = self.push(
            Layout {
                ty,
                form: Form::Environment,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size,
                object_align: align,
                fields,
                variants: Vec::new(),
                counted,
            },
            None,
        )?;
        self.by_environment.insert(instance, layout);
        Ok(layout)
    }

    pub fn cell(&mut self, ty: TypeId) -> Result<LayoutId, String> {
        if let Some(&layout) = self.by_cell.get(&ty) {
            return Ok(layout);
        }
        let (fields, size, align, counted) = self.fields(vec![ty])?;
        let layout = self.push(
            Layout {
                ty,
                form: Form::Cell,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size,
                object_align: align,
                fields,
                variants: Vec::new(),
                counted,
            },
            None,
        )?;
        self.by_cell.insert(ty, layout);
        Ok(layout)
    }

    fn boxed(&mut self, ty: TypeId) -> Result<LayoutId, String> {
        if let Some(&layout) = self.by_boxed.get(&ty) {
            return Ok(layout);
        }
        let (fields, size, align, counted) = self.fields(vec![ty])?;
        if fields[0].offset != size_of::<Header>() as u32 {
            return Err("native boxed field does not follow its header".to_owned());
        }
        let layout = self.push(
            Layout {
                ty,
                form: Form::Boxed,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size,
                object_align: align,
                fields,
                variants: Vec::new(),
                counted,
            },
            None,
        )?;
        self.by_boxed.insert(ty, layout);
        Ok(layout)
    }

    /// The object that holds another function type's value at `ty`.
    fn bridge(&mut self, ty: TypeId) -> Result<(), String> {
        if !self.by_bridge.contains_key(&ty) {
            let layout = self.push(
                Layout {
                    form: Form::Bridge,
                    object_size: size_of::<Bridge>() as u32,
                    object_align: align_of::<Bridge>() as u32,
                    counted: vec![abi::BRIDGE_TARGET],
                    ..Self::callable(ty)
                },
                None,
            )?;
            self.by_bridge.insert(ty, layout);
            self.callback_types.insert(ty);
        }
        Ok(())
    }

    pub fn dictionary(&mut self, ty: TypeId, bounds: u32) -> Result<LayoutId, String> {
        if let Some(&layout) = self.by_dictionary.get(&(ty, bounds)) {
            return Ok(layout);
        }
        if !matches!(self.types.get(ty), Some(Shape::Dict(..))) {
            return Err(format!(
                "native dictionary needs a dictionary type {}",
                ty.0
            ));
        }
        let first = (size_of::<Header>() + size_of::<u64>()) as u32;
        let size = bounds
            .checked_mul(POINTER_SIZE)
            .and_then(|bytes| first.checked_add(bytes))
            .ok_or_else(|| "native dictionary layout exceeds u32".to_owned())?;
        let mut counted = Vec::new();
        counted
            .try_reserve_exact(bounds as usize)
            .map_err(|_| "native dictionary has too many witnesses".to_owned())?;
        for index in 0..bounds {
            counted.push(first + index * POINTER_SIZE);
        }
        let layout = self.push(
            Layout {
                ty,
                form: Form::Dictionary,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size,
                object_align: POINTER_ALIGN.max(align_of::<Header>() as u32),
                fields: Vec::new(),
                variants: Vec::new(),
                counted,
            },
            None,
        )?;
        self.by_dictionary.insert((ty, bounds), layout);
        Ok(layout)
    }

    pub(super) fn prepare_bridge(
        &mut self,
        world: &RunWorld,
        root: LayoutId,
    ) -> Result<(), String> {
        enum Visit {
            Enter(LayoutId),
            Leave,
        }

        let mut pending = vec![Visit::Enter(root)];

        let mut active = Vec::new();
        while let Some(visit) = pending.pop() {
            let Visit::Enter(id) = visit else {
                active.pop();
                continue;
            };
            let layout = self
                .entries
                .get(id.0 as usize)
                .cloned()
                .ok_or_else(|| format!("native bridge names unknown layout {}", id.0))?;
            let shape = self
                .types
                .get(layout.ty)
                .cloned()
                .ok_or_else(|| format!("native bridge names unknown type {}", layout.ty.0))?;
            if self.by_boxed.contains_key(&layout.ty)
                || matches!(shape, Shape::Param(_) | Shape::Dict(..))
            {
                continue;
            }
            if self.expands(layout.ty, &active) {
                return Err(format!("native bridge recursively expands type {shape:?}"));
            }
            self.boxed(layout.ty)?;
            active.push(layout.ty);
            pending.push(Visit::Leave);
            let mut children = Vec::new();
            match layout.form {
                Form::Sequence { element } => children.push(element),
                Form::Callable => {
                    self.bridge(layout.ty)?;
                    children.extend(shape.components());
                }
                Form::Task { result } => children.push(result),
                Form::Channel { element } => {
                    children.push(self.types.intern(Shape::Enum(world.option, vec![element])));
                }
                Form::Erased
                | Form::Dictionary
                | Form::Bridge
                | Form::Fault
                | Form::Handle { .. }
                | Form::Scalar(_)
                | Form::Text => {}
                _ => {
                    children.extend(layout.fields.iter().map(|field| field.ty));
                    for variant in layout.variants.iter().flatten() {
                        children.extend(variant.fields.iter().map(|field| field.ty));
                    }
                }
            }
            let layouts = children
                .into_iter()
                .filter(|&ty| !self.types.is_never(ty))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|ty| self.define(world, ty))
                .collect::<Result<Vec<_>, _>>()?;
            pending.extend(layouts.into_iter().rev().map(Visit::Enter));
        }
        Ok(())
    }

    pub(super) fn prepare_callbacks(
        &mut self,
        world: &RunWorld,
        root: LayoutId,
    ) -> Result<Vec<TypeId>, String> {
        let outer = self
            .entries
            .get(root.0 as usize)
            .ok_or_else(|| format!("native callbacks name unknown layout {}", root.0))?;
        if outer.form != Form::Tuple {
            return Ok(Vec::new());
        }
        let operands: Vec<_> = outer.fields.iter().map(|field| field.ty).collect();
        let mut found = Vec::new();
        for ty in operands {
            let holder = self.define(world, ty)?;
            let row = self.layout(holder);
            let Form::Struct { .. } = row.form else {
                continue;
            };
            if row.fields.len() != 1 {
                continue;
            }
            let callback = row.fields[0].ty;
            let layout = self.define(world, callback)?;
            if self.layout(layout).form != Form::Callable {
                continue;
            }
            if self.callback_types.contains(&callback) {
                continue;
            }
            let signature = self
                .types
                .get(callback)
                .cloned()
                .ok_or_else(|| format!("native callback names unknown type {}", callback.0))?;
            let (Shape::Callable(params, result) | Shape::Closure(params, result)) = signature
            else {
                return Err("native callback has no callable signature".to_owned());
            };
            for ty in params.into_iter().chain(std::iter::once(result)) {
                let layout = self.define(world, ty)?;
                self.prepare_bridge(world, layout)?;
            }
            self.callback_types.insert(callback);
            found.push(callback);
        }
        Ok(found)
    }

    pub(super) fn has_callback(&self, ty: TypeId) -> bool {
        self.callback_types.contains(&ty)
    }

    pub(super) fn defined(&self, ty: TypeId) -> Option<LayoutId> {
        self.by_type.get(&ty).copied()
    }

    pub(super) fn bridge_layout(&self, ty: TypeId) -> Option<LayoutId> {
        self.by_bridge.get(&ty).copied()
    }

    pub(super) fn box_layout(&self, ty: TypeId) -> Option<LayoutId> {
        self.by_boxed.get(&ty).copied()
    }

    pub fn option(&mut self, world: &RunWorld, element: TypeId) -> Result<LayoutId, String> {
        let ty = self.types.intern(Shape::Enum(world.option, vec![element]));
        self.define(world, ty)
    }

    pub(super) fn task(&mut self, world: &RunWorld, result: TypeId) -> Result<LayoutId, String> {
        let ty = self.types.intern(Shape::Task(result));
        self.define(world, ty)
    }

    pub(super) fn fault(&mut self, world: &RunWorld) -> Result<LayoutId, String> {
        let ty = self.types.intern(Shape::Struct(FAULT, Vec::new()));
        self.define(world, ty)
    }

    fn expands(&self, ty: TypeId, active: &[TypeId]) -> bool {
        let Some(shape) = self.types.get(ty) else {
            return false;
        };
        active.iter().any(|&ancestor| {
            let Some(previous) = self.types.get(ancestor) else {
                return false;
            };
            let (older, newer) = match (previous, shape) {
                (Shape::Struct(left, older), Shape::Struct(right, newer)) if left == right => {
                    (older, newer)
                }
                (Shape::Enum(left, older), Shape::Enum(right, newer)) if left == right => {
                    (older, newer)
                }
                _ => return false,
            };
            older.len() == newer.len()
                && older != newer
                && older
                    .iter()
                    .zip(newer)
                    .all(|(&old, &new)| self.contains_type(new, old))
        })
    }

    fn contains_type(&self, whole: TypeId, part: TypeId) -> bool {
        let mut pending = vec![whole];
        let mut seen = HashSet::new();
        while let Some(ty) = pending.pop() {
            if ty == part {
                return true;
            }
            if seen.insert(ty)
                && let Some(shape) = self.types.get(ty)
            {
                pending.extend(shape.components());
            }
        }
        false
    }

    pub(super) fn reference(&mut self, ty: TypeId, name: String) -> Result<LayoutId, String> {
        if !matches!(
            self.types.get(ty),
            Some(Shape::Callable(..) | Shape::Closure(..))
        ) {
            return Err(format!("native reference needs a callable type {}", ty.0));
        }
        self.push(Self::callable(ty), Some(name))
    }

    pub(super) fn reference_name(&self, id: LayoutId) -> Option<&str> {
        self.reference_names.get(id.0 as usize)?.as_deref()
    }

    fn push(&mut self, layout: Layout, name: Option<String>) -> Result<LayoutId, String> {
        let id =
            LayoutId(u32::try_from(self.entries.len()).map_err(|_| "too many native layouts")?);
        self.entries.push(layout);
        self.reference_names.push(name);
        Ok(id)
    }

    pub fn layout(&self, id: LayoutId) -> &Layout {
        &self.entries[id.0 as usize]
    }

    pub fn entries(&self) -> &[Layout] {
        &self.entries
    }

    pub(super) fn bind_receiver(
        &mut self,
        template: TypeId,
        receiver: TypeId,
    ) -> Result<(), String> {
        let mut binding = Binding::default();
        if !self.types.bind(template, receiver, &mut binding) {
            return Err("closer does not accept its concrete receiver".to_owned());
        }
        self.receivers.insert(receiver, binding);
        Ok(())
    }

    pub(super) fn resolve(&mut self, instance: Instance, ty: TypeId) -> Result<TypeId, String> {
        let Some(receiver) = instance.receiver else {
            return Ok(ty);
        };
        if self.types.params(ty) == 0 {
            return Ok(ty);
        }
        if let Some(&actual) = self.substitutions.get(&(receiver, ty)) {
            return Ok(actual);
        }
        let actual = self
            .types
            .instantiate(ty, &self.receivers[&receiver])
            .ok_or("unbound type in a resource closer")?;
        if self.types.depth(actual) > MAX_TYPE_DEPTH {
            return Err("resource closer exceeds the image type depth".to_owned());
        }
        self.substitutions.insert((receiver, ty), actual);
        Ok(actual)
    }

    pub(super) fn resolve_type(&mut self, instance: Instance, ty: Type) -> Result<Type, String> {
        match ty.id() {
            Some(id) => Ok(ty.with(self.resolve(instance, id)?)),
            None => Ok(ty),
        }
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
            Shape::Closure(..) | Shape::Callable(..) => Ok(Self::callable(ty)),
            Shape::Param(_) => Ok(Self::pointer(ty, Form::Erased)),
            Shape::Dict(..) => Ok(Self::pointer(ty, Form::Dictionary)),
            Shape::Task(result) => {
                let counted = if matches!(self.types.get(result), Some(Shape::Never)) {
                    Vec::new()
                } else if self.value(result)?.2 {
                    vec![abi::TASK_RESULT as u32]
                } else {
                    Vec::new()
                };
                Ok(Layout {
                    ty,
                    form: Form::Task { result },
                    value_size: POINTER_SIZE,
                    value_align: POINTER_ALIGN,
                    object_size: size_of::<TaskObject>() as u32,
                    object_align: align_of::<TaskObject>() as u32,
                    fields: Vec::new(),
                    variants: Vec::new(),
                    counted,
                })
            }
            Shape::Chan(element) => Ok(Layout {
                ty,
                form: Form::Channel { element },
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size_of::<wizexec::compiled::channel::Channel>() as u32,
                object_align: align_of::<wizexec::compiled::channel::Channel>() as u32,
                fields: Vec::new(),
                variants: Vec::new(),
                counted: Vec::new(),
            }),
            Shape::Struct(FAULT, arguments) if arguments.is_empty() => Ok(Layout {
                ty,
                form: Form::Fault,
                value_size: POINTER_SIZE,
                value_align: POINTER_ALIGN,
                object_size: size_of::<wizexec::compiled::fault::Fault>() as u32,
                object_align: align_of::<wizexec::compiled::fault::Fault>() as u32,
                fields: Vec::new(),
                variants: Vec::new(),
                counted: Vec::new(),
            }),
            Shape::Tuple(fields) => {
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
                if matches!(Rep::of_struct(declaration), Rep::Host(_) | Rep::Secret) {
                    if arguments.len() != info.generics as usize {
                        return Err(format!(
                            "native layout has wrong arguments for struct {}",
                            info.name
                        ));
                    }
                    return Ok(Layout {
                        ty,
                        form: Form::Handle { declaration },
                        value_size: POINTER_SIZE,
                        value_align: POINTER_ALIGN,
                        object_size: size_of::<wizexec::compiled::bridge::Handle>() as u32,
                        object_align: align_of::<wizexec::compiled::bridge::Handle>() as u32,
                        fields: Vec::new(),
                        variants: Vec::new(),
                        counted: Vec::new(),
                    });
                }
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
                    if payload.iter().any(|&ty| self.types.is_never(ty)) {
                        variants.push(None);
                        continue;
                    }
                    let (fields, size, align, counted) = self.fields(payload)?;
                    object_size = object_size.max(size);
                    object_align = object_align.max(align);
                    variants.push(Some(Variant {
                        size,
                        align,
                        fields,
                        counted,
                    }));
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
            Shape::Never => Err(format!("native layout refuses unsupported shape {shape:?}")),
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

    fn callable(ty: TypeId) -> Layout {
        Layout {
            ty,
            form: Form::Callable,
            value_size: POINTER_SIZE,
            value_align: POINTER_ALIGN,
            object_size: size_of::<Closure>() as u32,
            object_align: align_of::<Closure>() as u32,
            fields: Vec::new(),
            variants: Vec::new(),
            counted: Vec::new(),
        }
    }

    fn pointer(ty: TypeId, form: Form) -> Layout {
        Layout {
            ty,
            form,
            value_size: POINTER_SIZE,
            value_align: POINTER_ALIGN,
            object_size: size_of::<Header>() as u32,
            object_align: align_of::<Header>() as u32,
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
        offset: u32,
        align: u32,
    ) -> Result<(Vec<Field>, u32, u32, Vec<u32>), String> {
        self.pack_with(types.into_iter().map(|ty| (ty, false)), offset, align)
    }

    fn pack_with(
        &self,
        types: impl IntoIterator<Item = (TypeId, bool)>,
        mut offset: u32,
        mut align: u32,
    ) -> Result<(Vec<Field>, u32, u32, Vec<u32>), String> {
        let mut fields = Vec::new();
        let mut counted = Vec::new();
        for (ty, cell) in types {
            let (size, field_align, is_counted) = if cell {
                (POINTER_SIZE, POINTER_ALIGN, true)
            } else {
                self.value(ty)?
            };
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
            Shape::Map(..)
            | Shape::Set(_)
            | Shape::Deque(_)
            | Shape::Heap(_)
            | Shape::Str
            | Shape::Tuple(_)
            | Shape::Struct(..)
            | Shape::Enum(..)
            | Shape::Closure(..)
            | Shape::Callable(..)
            | Shape::Param(_)
            | Shape::Dict(..)
            | Shape::Task(_)
            | Shape::Chan(_) => Ok((POINTER_SIZE, POINTER_ALIGN, true)),
            Shape::Bytes | Shape::List(_) => Ok((
                size_of::<Sequence>() as u32,
                align_of::<Sequence>() as u32,
                true,
            )),
            Shape::Never => Err(format!(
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
