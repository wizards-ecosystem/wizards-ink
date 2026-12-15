use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::code::{
    Body, BodyId, Callee, CaptureSrc, CaptureStorage, CleanupPlan, FailureMetadata, FailureProbe,
    FailureProbePhase, FailureSite, FailureSiteKind, Mode, Number, Numeric, Op, Operand,
    OwnershipClass, ParamDecl, ParamMode, Place, PlanKind, Program, Proj, Root, Shape, Type,
    TypeId, Types, Writeback, instructions,
};
use crate::expr::{Align, FmtKind, FormatSpec};
#[cfg(not(target_family = "wasm"))]
use crate::foreign::binding::{Binding, Callback, Cross, Returns, Scalar};
#[cfg(not(target_family = "wasm"))]
use crate::foreign::declaration::{Declaration, Function, Wit};
use crate::ids::{BuiltinId, Close, ClosureId, ConstId, EnumId, FnId, ItemId, MainAbi, StructId};
use crate::language;
use crate::language::std_modules;
use crate::numeric::{FloatKind, IntKind, NumKind, NumOp};
use crate::span::Span;

use super::{
    Catalogue, FIRST_LEVEL, FORMAT_VERSION, Field, ImageError, MAGIC, MAX_IMAGE_BYTES, Site,
    shape_tag,
};

trait Encode {
    fn encode(self, writer: &mut Writer<'_>);
}

macro_rules! encode_as {
    ($($ty:ty => |$value:ident, $writer:ident| $write:expr;)*) => {
        $(impl Encode for $ty {
            fn encode(self, $writer: &mut Writer<'_>) {
                let $value = self;
                $write;
            }
        })*
    };
}

encode_as! {
    u32 => |value, writer| writer.u32(value);
    i64 => |value, writer| writer.i64(value);
    f64 => |value, writer| writer.u64(value.to_bits());
    bool => |value, writer| writer.bool(value);
    FnId => |value, writer| writer.u32(value.0);
    StructId => |value, writer| writer.u32(value.0);
    EnumId => |value, writer| writer.u32(value.0);
    ConstId => |value, writer| writer.u32(value.0);
    BodyId => |value, writer| writer.u32(value.0);
    BuiltinId => |value, writer| writer.builtin(value);
    Operand => |value, writer| writer.operand(value);
    Place => |value, writer| writer.place(value);
    Root => |value, writer| writer.root(value);
    Numeric => |value, writer| writer.numeric(value);
    Callee => |value, writer| writer.callee(value);
    OwnershipClass => |value, writer| writer.ownership(value);
    Option<u32> => |value, writer| writer.option(value.as_ref(), |writer, reg| writer.u32(*reg));
}

macro_rules! write_op {
    ($($(#[$doc:meta])* $code:literal $name:ident $(($($field:ident: $ty:ty),*))?,)*) => {
        fn op_fields(&mut self, op: Op) {
            match op {
                $(Op::$name $(($($field),*))? => {
                    self.u8($code);
                    $($(Encode::encode($field, self);)*)?
                })*
            }
        }
    };
}

struct Writer<'program> {
    bytes: Vec<u8>,
    /// The program's types, and the image's table: each type the encoding names, numbered as it first
    /// names it, its components before it.
    types: &'program Types,
    table: Vec<Shape>,
    numbered: HashMap<TypeId, u32>,
    /// The program's builtin to its index in the image's own builtin table.
    builtins: BTreeMap<u32, u32>,
    /// Every fixed-width field written, when the caller asked for the image's structure.
    fields: Option<Vec<Field>>,
    /// The instruction being written: its first byte, and the next operand's index once its opcode is written.
    instruction: Option<(usize, Option<(u8, u8)>)>,
    counting: bool,
    /// The part of the image being written, which names its counts and data.
    part: &'static str,
}

pub(super) fn image(program: &Program, catalogue: &Catalogue) -> Result<Vec<u8>, ImageError> {
    image_with(program, catalogue, None).map(|(bytes, _)| bytes)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn declarations(program: &Program) -> Result<Vec<u8>, ImageError> {
    super::declaration_sites(
        &program.world.modules,
        &program.bindings,
        &program.components,
    )
    .map_err(ImageError::Unrepresentable)?;
    if !program.components.iter().all(|site| {
        site.declaration
            .imports
            .iter()
            .chain(&site.declaration.functions)
            .chain(
                site.declaration
                    .resources
                    .iter()
                    .flat_map(|resource| &resource.methods),
            )
            .all(|function| {
                function
                    .params
                    .iter()
                    .chain(std::iter::once(&function.result))
                    .all(bounded_wit)
            })
    }) {
        return Err(ImageError::Unrepresentable(
            "a foreign type exceeds the format's nesting limit",
        ));
    }
    let mut writer = Writer::new(&program.types, None);
    writer.bytes.extend_from_slice(&super::DECLARATIONS_MAGIC);
    writer.part = "modules";
    writer.seq(&program.world.modules, |writer, module| writer.str(module));
    writer.part = "foreign";
    writer.foreign(program);
    if writer.bytes.len() > MAX_IMAGE_BYTES {
        return Err(ImageError::Unrepresentable(
            "the declarations are larger than the format allows",
        ));
    }
    super::read::declarations(&writer.bytes)
        .map_err(|_| ImageError::Unrepresentable("foreign declarations cannot be decoded"))?;
    Ok(writer.bytes)
}

#[cfg(not(target_family = "wasm"))]
fn bounded_wit(root: &Wit) -> bool {
    let mut pending = vec![(root, 0_u32)];
    while let Some((wit, depth)) = pending.pop() {
        if depth >= super::MAX_FOREIGN_TYPE_DEPTH {
            return false;
        }
        match wit {
            Wit::List(value) | Wit::Option(value) => pending.push((value, depth + 1)),
            Wit::Result(ok, error) => {
                pending.push((ok, depth + 1));
                pending.push((error, depth + 1));
            }
            Wit::Tuple(values) => pending.extend(values.iter().map(|value| (value, depth + 1))),
            _ => {}
        }
    }
    true
}

pub(super) fn image_fields(
    program: &Program,
    catalogue: &Catalogue,
) -> Result<(Vec<u8>, Vec<Field>), ImageError> {
    image_with(program, catalogue, Some(Vec::new()))
        .map(|(bytes, fields)| (bytes, fields.unwrap_or_default()))
}

fn image_with(
    program: &Program,
    catalogue: &Catalogue,
    fields: Option<Vec<Field>>,
) -> Result<(Vec<u8>, Option<Vec<Field>>), ImageError> {
    let mut size = super::VerifierSize::default();
    for body in &program.bodies {
        if !size.instructions(body.registers, body.code.len()) || !size.frames(&body.frames) {
            return Err(ImageError::Unrepresentable(
                "the program exceeds the verifier's register, instruction or frame limits",
            ));
        }
    }
    let mut head = Writer::new(&program.types, fields.as_ref().map(|_| Vec::new()));
    head.bytes.extend_from_slice(&MAGIC);
    head.u32(FORMAT_VERSION);
    head.str(FIRST_LEVEL);
    head.part = "builtins";
    head.builtin_table(program)?;
    let mut writer = Writer::new(&program.types, fields);
    writer.builtins = head.builtins.clone();
    writer.part = "world";
    writer.world(program, catalogue)?;
    writer.part = "bodies";
    writer.seq(&program.bodies, Writer::body);
    writer.part = "fns";
    writer.fns(program)?;
    writer.part = "tests";
    writer.seq(&program.tests, |writer, body| writer.u32(body.0));
    writer.part = "consts";
    writer.seq(&program.consts, |writer, body| writer.u32(body.0));
    writer.part = "main";
    writer.option(program.main.as_ref(), |writer, main| {
        writer.u32(main.function.0);
        writer.u8(match main.abi {
            MainAbi::Ambient => 0,
            MainAbi::RootCaps => 1,
        });
    });
    writer.part = "strings";
    writer.seq(&program.strings, |writer, text| writer.str(text));
    writer.part = "numbers";
    writer.seq(&program.numbers, |writer, number| writer.number(*number));
    writer.part = "specs";
    writer.seq(&program.specs, |writer, spec| writer.spec(*spec));
    writer.part = "paths";
    writer.seq(&program.paths, |writer, path| {
        writer.seq(path, |writer, proj| writer.proj(*proj));
    });
    writer.part = "captures";
    writer.seq(&program.captures, |writer, captures| {
        writer.seq(captures, |writer, capture| writer.capture_src(*capture));
    });
    writer.part = "writebacks";
    writer.seq(&program.writebacks, |writer, writebacks| {
        writer.seq(writebacks, Writer::writeback);
    });
    writer.part = "cleanups";
    writer.seq(&program.cleanups, Writer::cleanup);
    writer.call_tables(program);
    writer.part = "closures";
    let mut closures: Vec<_> = program.closure_bodies.iter().collect();
    closures.sort_unstable_by_key(|(key, _)| **key);
    writer.seq(&closures, |writer, ((module, site, instance), body)| {
        writer.u32(*module);
        writer.closure_id(*site);
        writer.u32(*instance);
        writer.u32(body.0);
    });
    writer.part = "foreign";
    writer.foreign(program);
    writer.part = "locations";
    let locations: Vec<_> = program.locations.parts().collect();
    writer.seq(&locations, |writer, (path, source)| {
        writer.str(path);
        writer.str(source);
    });
    head.part = "types";
    let table = std::mem::take(&mut writer.table);
    head.seq(&table, Writer::shape);
    let offset = head.bytes.len();
    head.bytes.append(&mut writer.bytes);
    if let (Some(fields), Some(tail)) = (head.fields.as_mut(), writer.fields) {
        fields.extend(tail.into_iter().map(|field| Field {
            offset: field.offset + offset,
            ..field
        }));
    }
    if head.bytes.len() > MAX_IMAGE_BYTES {
        return Err(ImageError::Unrepresentable(
            "the image is larger than the format allows",
        ));
    }
    Ok((head.bytes, head.fields))
}

/// Every builtin the program can reach: by reference, by call, or as a resource's `close`.
fn used_builtins(program: &Program) -> BTreeSet<u32> {
    let mut used = BTreeSet::new();
    for body in &program.bodies {
        for op in &body.code {
            if let Op::BuiltinRef(_, id) | Op::Call(_, Callee::Builtin(id), ..) = *op {
                used.insert(id.0);
            }
        }
    }
    for info in &program.world.structs {
        if let Some(Close::Builtin(id)) = info.close {
            used.insert(id.0);
        }
    }
    used
}

impl<'program> Writer<'program> {
    fn new(types: &'program Types, fields: Option<Vec<Field>>) -> Self {
        Self {
            bytes: Vec::new(),
            types,
            table: Vec::new(),
            numbered: HashMap::new(),
            builtins: BTreeMap::new(),
            fields,
            instruction: None,
            counting: false,
            part: "header",
        }
    }

    /// The image's number for a type, given when the encoding first names it, after its components'.
    fn type_number(&mut self, id: TypeId) -> u32 {
        if let Some(&number) = self.numbered.get(&id) {
            return number;
        }
        let types = self.types;
        let shape = types.shape(id);
        let parts: Vec<TypeId> = shape
            .components()
            .collect::<Vec<_>>()
            .into_iter()
            .map(|part| TypeId(self.type_number(part)))
            .collect();
        let shape = shape.rebuilt(&parts);
        let number = self.table.len() as u32;
        self.table.push(shape);
        self.numbered.insert(id, number);
        number
    }

    fn type_id(&mut self, id: TypeId) {
        let number = self.type_number(id);
        self.u32(number);
    }

    fn shape(&mut self, shape: &Shape) {
        self.u8(shape_tag(shape));
        match shape {
            Shape::Fixed(kind) => self.int_kind(*kind),
            Shape::Raw(kind) => self.float_kind(*kind),
            Shape::Struct(id, args) => {
                self.u32(id.0);
                self.seq(args, |writer, arg| writer.u32(arg.0));
            }
            Shape::Enum(id, args) => {
                self.u32(id.0);
                self.seq(args, |writer, arg| writer.u32(arg.0));
            }
            Shape::Tuple(parts) => self.seq(parts, |writer, part| writer.u32(part.0)),
            Shape::Closure(params, result) | Shape::Callable(params, result) => {
                self.seq(params, |writer, param| writer.u32(param.0));
                self.u32(result.0);
            }
            Shape::Param(index) => self.u32(*index),
            Shape::Dict(interface, args) => {
                self.u32(*interface);
                self.seq(args, |writer, arg| writer.u32(arg.0));
            }
            shape => {
                for part in shape.components() {
                    self.u32(part.0);
                }
            }
        }
    }

    fn call_tables(&mut self, program: &Program) {
        self.part = "decompositions";
        self.seq(&program.decompositions, |writer, decomposition| {
            writer.u32(decomposition.nominal.0);
            writer.seq(&decomposition.fields, |writer, class| {
                writer.ownership(*class);
            });
        });
        self.part = "dictionary calls";
        self.seq(&program.dictionary_calls, |writer, call| {
            writer.u32(call.function.0);
            writer.seq(&call.params, |writer, param| writer.param(*param));
        });
        self.part = "bound calls";
        self.seq(&program.bound_calls, |writer, call| {
            writer.seq(&call.params, |writer, param| writer.param(*param));
            writer.u32(call.interface);
            writer.seq(&call.types, |writer, ty| writer.type_id(*ty));
            writer.type_id(call.result);
            writer.seq(&call.arms, |writer, arm| writer.u32(*arm));
        });
        self.part = "conformances";
        self.seq(&program.conformances, |writer, conformance| {
            writer.option(conformance.interface.as_ref(), |writer, interface| {
                writer.u32(*interface);
            });
            writer.u32(conformance.generics);
            writer.seq(&conformance.args, |writer, ty| writer.type_id(*ty));
            writer.seq(&conformance.witnesses, |writer, (interface, args)| {
                writer.u32(*interface);
                writer.seq(args, |writer, ty| writer.type_id(*ty));
            });
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn foreign(&mut self, program: &Program) {
        self.seq(&program.components, |writer, site| {
            writer.u32(site.module.0);
            writer.u32(site.item);
            writer.declaration(&site.declaration);
        });
        self.seq(&program.bindings, |writer, site| {
            writer.u32(site.module.0);
            writer.u32(site.item);
            writer.binding(&site.binding);
        });
    }

    #[cfg(target_family = "wasm")]
    fn foreign(&mut self, _: &Program) {
        self.len(0);
        self.len(0);
    }

    fn record(&mut self, width: u8, first: u8) {
        if self.fields.is_none() {
            return;
        }
        let offset = self.bytes.len();
        let site = match self.instruction {
            Some((start, None)) if start == offset => {
                self.instruction = Some((start, Some((first, 0))));
                Site::Opcode
            }
            Some((start, Some((code, index)))) => {
                self.instruction = Some((start, Some((code, index + 1))));
                Site::Operand { code, index }
            }
            _ if self.counting => Site::Count(self.part),
            _ => Site::Data(self.part),
        };
        if let Some(fields) = self.fields.as_mut() {
            fields.push(Field {
                offset,
                width,
                site,
            });
        }
    }

    fn u8(&mut self, value: u8) {
        self.record(1, value);
        self.bytes.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.record(4, 0);
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.record(8, 0);
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.record(8, 0);
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn len(&mut self, len: usize) {
        self.counting = true;
        self.u32(u32::try_from(len).expect("an in-memory table fits a u32 count"));
        self.counting = false;
    }

    fn str(&mut self, text: &str) {
        self.len(text.len());
        self.bytes.extend_from_slice(text.as_bytes());
    }

    fn seq<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.len(items.len());
        for item in items {
            each(self, item);
        }
    }

    fn option<T>(&mut self, value: Option<&T>, each: impl FnOnce(&mut Self, &T)) {
        match value {
            None => self.u8(0),
            Some(value) => {
                self.u8(1);
                each(self, value);
            }
        }
    }

    fn span(&mut self, span: Span) {
        self.u32(span.start);
        self.u32(span.end);
    }

    fn builtin(&mut self, id: BuiltinId) {
        let index = self.builtins[&id.0];
        self.u32(index);
    }

    fn builtin_table(&mut self, program: &Program) -> Result<(), ImageError> {
        let mut table = Vec::new();
        for id in used_builtins(program) {
            let signature = program
                .world
                .builtins
                .get(id as usize)
                .and_then(|declared| language::signature(declared.id.0 as usize))
                .ok_or(ImageError::Unrepresentable(
                    "a builtin outside the program's table or this toolchain's catalogue",
                ))?;
            table.push((signature, id));
        }
        table.sort_unstable();
        self.len(table.len());
        for (index, (signature, id)) in table.into_iter().enumerate() {
            self.str(signature);
            self.builtins.insert(id, index as u32);
        }
        Ok(())
    }

    fn world(&mut self, program: &Program, catalogue: &Catalogue) -> Result<(), ImageError> {
        let world = &program.world;
        if world.modules.len() != std_modules() + program.locations.len() {
            return Err(ImageError::Unrepresentable(
                "every module after the standard ones has a location",
            ));
        }
        let structs_lead = world.structs.len() >= catalogue.structs.len()
            && world
                .structs
                .iter()
                .zip(&catalogue.structs)
                .all(|(info, name)| info.name == *name);
        let enums_lead = world.enums.len() >= catalogue.enums.len()
            && world
                .enums
                .iter()
                .zip(&catalogue.enums)
                .all(|(info, (name, variants))| info.name == *name && info.variants == *variants);
        if !structs_lead || !enums_lead {
            return Err(ImageError::Unrepresentable(
                "the program's types do not begin with this toolchain's built-in types",
            ));
        }
        if world
            .enums
            .iter()
            .any(|info| info.payloads.len() != info.variants.len())
            || world
                .structs
                .iter()
                .any(|info| info.fields.len() != info.field_types.len())
        {
            return Err(ImageError::Unrepresentable(
                "every field and variant payload has its types",
            ));
        }
        self.seq(&world.modules, |writer, name| writer.str(name));
        self.seq(&world.structs, |writer, info| {
            writer.str(&info.name);
            writer.u32(info.generics);
            let fields: Vec<_> = info.fields.iter().zip(&info.field_types).collect();
            writer.seq(&fields, |writer, (field, ty)| {
                writer.str(field);
                writer.type_id(**ty);
            });
            writer.option(info.close.as_ref(), |writer, close| match *close {
                Close::Fn(id) => {
                    writer.u8(0);
                    writer.u32(id.0);
                }
                Close::Builtin(id) => {
                    writer.u8(1);
                    writer.builtin(id);
                }
            });
        });
        self.seq(&world.enums, |writer, info| {
            writer.str(&info.name);
            writer.u32(info.generics);
            let variants: Vec<_> = info.variants.iter().zip(&info.payloads).collect();
            writer.seq(&variants, |writer, (name, payload)| {
                writer.str(name);
                writer.seq(payload, |writer, ty| writer.type_id(*ty));
            });
            writer.seq(&info.labels, |writer, labels| {
                writer.seq(labels, |writer, label| writer.str(label));
            });
        });
        for id in [world.range, world.caps, world.utf8_error] {
            self.u32(id.0);
        }
        for id in [
            world.option,
            world.result,
            world.parse_error,
            world.fs_error,
            world.desc,
            world.fault_kind,
        ] {
            self.u32(id.0);
        }
        self.option(world.domains.as_ref(), |writer, domains| {
            writer.u32(domains.arena.0);
            writer.u32(domains.graph.0);
        });
        Ok(())
    }

    fn fns(&mut self, program: &Program) -> Result<(), ImageError> {
        if program.fns.len() != program.world.fns.len() {
            return Err(ImageError::Unrepresentable("every function has one body"));
        }
        for (&body, info) in program.fns.iter().zip(&program.world.fns) {
            let body = program
                .bodies
                .get(body.0 as usize)
                .ok_or(ImageError::Unrepresentable(
                    "a function names an existing body",
                ))?;
            if body.name != info.name || body.module != info.module || body.span != info.span {
                return Err(ImageError::Unrepresentable(
                    "a function's body carries its name, module and span",
                ));
            }
        }
        let fns: Vec<_> = program.fns.iter().zip(&program.world.fns).collect();
        self.seq(&fns, |writer, (body, info)| {
            writer.u32(body.0);
            writer.item(info.site);
            writer.u32(info.instance);
        });
        Ok(())
    }

    fn item(&mut self, item: ItemId) {
        match item {
            ItemId::Main => self.u8(0),
            ItemId::Item(index) => {
                self.u8(1);
                self.u32(index);
            }
        }
    }

    fn closure_id(&mut self, id: ClosureId) {
        self.item(id.owner());
        self.u32(id.ordinal());
    }

    fn body(&mut self, body: &Body) {
        self.part = "body failure metadata";
        self.option(body.failure_metadata.as_ref(), Self::failure_metadata);
        self.part = "body name";
        self.str(&body.name);
        self.part = "body module";
        self.u32(body.module.0);
        self.part = "body span";
        self.span(body.span);
        self.part = "body site";
        self.option(body.site.as_ref(), |writer, (module, site, instance)| {
            writer.u32(module.0);
            writer.closure_id(*site);
            writer.u32(*instance);
        });
        self.part = "body generics";
        self.u32(body.generics);
        self.part = "body params";
        self.seq(&body.params, |writer, param| writer.param(*param));
        self.part = "body captures";
        self.seq(&body.captures, |writer, capture| {
            writer.u8(match capture.storage {
                CaptureStorage::Cell => 0,
                CaptureStorage::Snapshot => 1,
            });
            writer.ownership(capture.ownership);
            writer.type_id(capture.ty);
        });
        self.part = "body registers";
        self.u32(body.registers);
        self.part = "body persistent";
        self.u32(body.persistent);
        self.part = "body entry";
        self.seq(&body.entry, |writer, ty| writer.ty(*ty));
        self.part = "body result";
        self.type_id(body.result);
        self.part = "body result ownership";
        self.seq(&body.result_ownership, |writer, class| {
            writer.ownership(*class);
        });
        self.part = "body unwind";
        self.seq(&body.unwind, |writer, plan| writer.u32(*plan));
        self.part = "body reuse capacity";
        self.u32(body.reuse_capacity);
        self.part = "body cells";
        let cells: Vec<_> = body.cells.iter().zip(&body.cell_types).collect();
        self.seq(&cells, |writer, (cell, ty)| {
            writer.u32(**cell);
            writer.type_id(**ty);
        });
        self.part = "body code";
        self.seq(&body.code, |writer, op| writer.op(*op));
        self.part = "body spans";
        self.seq(&body.spans, |writer, span| writer.span(*span));
        self.part = "body annotations";
        let annotations: Vec<_> = (0_u32..)
            .zip(&body.annotations)
            .filter_map(|(pc, ty)| Some((pc, (*ty)?)))
            .collect();
        self.seq(&annotations, |writer, &(pc, ty)| {
            writer.u32(pc);
            writer.type_id(ty);
        });
        self.part = "body frames";
        self.seq(&body.frames, |writer, frame| {
            writer.u32(frame.pc);
            match &frame.registers {
                Some(registers) => {
                    writer.u8(0);
                    writer.seq(registers, |writer, &(reg, ty)| {
                        writer.u32(reg);
                        writer.ty(ty);
                    });
                }
                None => writer.u8(1),
            }
        });
        self.part = "body retires argument";
        self.bool(body.retires_argument);
        self.part = "body shadows";
        self.seq(&body.shadows, |writer, shadow| writer.u32(*shadow));
        self.part = "body shadow start";
        self.u32(body.shadow_start);
        self.part = "body shadow end";
        self.u32(body.shadow_end);
        self.part = "body shadow cleanups";
        self.seq(&body.shadow_cleanups, |writer, plan| writer.u32(*plan));
        self.part = "body holds channels";
        self.bool(body.holds_channels);
    }

    fn failure_metadata(&mut self, metadata: &FailureMetadata) {
        self.seq(&metadata.sites, |writer, site| {
            writer.u8(match site.kind {
                FailureSiteKind::TryPropagation => 0,
                FailureSiteKind::Panic => 1,
                FailureSiteKind::Assertion => 2,
                FailureSiteKind::HostError => 3,
                FailureSiteKind::Cleanup => 4,
                FailureSiteKind::Cancellation => 5,
                FailureSiteKind::ResourceLimit => 6,
                FailureSiteKind::ChildTaskFailure => 7,
            });
            match site.origin {
                FailureSite::Source { module, span } => {
                    writer.u8(0);
                    writer.u32(module.0);
                    writer.span(span);
                }
                FailureSite::HostEntry => writer.u8(1),
            }
        });
        self.seq(&metadata.entry_probes, |writer, probe| writer.probe(*probe));
        self.seq(&metadata.instructions, |writer, probes| {
            writer.seq(probes, |writer, probe| writer.probe(*probe));
        });
    }

    fn probe(&mut self, probe: FailureProbe) {
        self.u32(probe.site.0);
        match probe.phase {
            FailureProbePhase::OutcomeBranch { failure_when_taken } => {
                self.u8(0);
                self.bool(failure_when_taken);
            }
            FailureProbePhase::Signal => self.u8(1),
            FailureProbePhase::Boundary => self.u8(2),
        }
    }

    fn param(&mut self, param: ParamDecl) {
        self.u8(match param.mode {
            ParamMode::ByValue => 0,
            ParamMode::Inout => 1,
            ParamMode::Read => 2,
        });
        self.ownership(param.ownership);
    }

    fn ownership(&mut self, class: OwnershipClass) {
        self.u8(match class {
            OwnershipClass::None => 0,
            OwnershipClass::Counted => 1,
            OwnershipClass::Linear => 2,
            OwnershipClass::Resource => 3,
        });
    }

    fn int_kind(&mut self, kind: IntKind) {
        let index = IntKind::ALL
            .iter()
            .position(|known| *known == kind)
            .expect("every integer kind is listed");
        self.u8(index as u8);
    }

    fn float_kind(&mut self, kind: FloatKind) {
        self.u8(match kind {
            FloatKind::F32 => 0,
            FloatKind::F64 => 1,
        });
    }

    fn ty(&mut self, ty: Type) {
        match ty {
            Type::Void => self.u8(0),
            Type::Owned(id) => {
                self.u8(1);
                self.type_id(id);
            }
            Type::Lent(id) => {
                self.u8(2);
                self.type_id(id);
            }
        }
    }

    fn num_kind(&mut self, kind: NumKind) {
        match kind {
            NumKind::Int(kind) => {
                self.u8(0);
                self.int_kind(kind);
            }
            NumKind::Raw(kind) => {
                self.u8(1);
                self.float_kind(kind);
            }
        }
    }

    fn numeric(&mut self, numeric: Numeric) {
        self.u8(match numeric.op {
            NumOp::Add => 0,
            NumOp::Sub => 1,
            NumOp::Mul => 2,
            NumOp::Div => 3,
            NumOp::Rem => 4,
            NumOp::BitAnd => 5,
            NumOp::BitOr => 6,
            NumOp::BitXor => 7,
            NumOp::Shl => 8,
            NumOp::Shr => 9,
            NumOp::Neg => 10,
            NumOp::BitNot => 11,
        });
        self.num_kind(numeric.kind);
    }

    fn number(&mut self, number: Number) {
        match number {
            Number::Fixed(value) => {
                self.u8(0);
                self.int_kind(value.kind());
                let bits = value.bits();
                self.u64(bits as u64);
                self.u64((bits >> 64) as u64);
            }
            Number::Raw(value) => {
                self.u8(1);
                self.float_kind(value.kind());
                self.u64(value.bits());
            }
        }
    }

    fn spec(&mut self, spec: FormatSpec) {
        self.option(spec.align.as_ref(), |writer, align| {
            writer.u8(match align {
                Align::Left => 0,
                Align::Right => 1,
                Align::Center => 2,
            });
        });
        self.bool(spec.plus);
        self.bool(spec.zero);
        self.option(spec.width.as_ref(), |writer, width| writer.u32(*width));
        self.bool(spec.comma);
        self.option(spec.precision.as_ref(), |writer, precision| {
            writer.u32(*precision);
        });
        self.option(spec.kind.as_ref(), |writer, kind| {
            writer.u8(match kind {
                FmtKind::HexLower => 0,
                FmtKind::HexUpper => 1,
                FmtKind::Binary => 2,
                FmtKind::Scientific => 3,
                FmtKind::Percent => 4,
            });
        });
    }

    fn root(&mut self, root: Root) {
        match root {
            Root::Local(reg) => {
                self.u8(0);
                self.u32(reg);
            }
            Root::Capture(index) => {
                self.u8(1);
                self.u32(index);
            }
        }
    }

    fn place(&mut self, place: Place) {
        self.root(place.root);
        self.u32(place.path);
    }

    fn operand(&mut self, operand: Operand) {
        self.place(operand.place);
        self.u8(match operand.mode {
            Mode::Copy => 0,
            Mode::Move => 1,
            Mode::Borrow => 2,
        });
    }

    fn proj(&mut self, proj: Proj) {
        let (tag, value) = match proj {
            Proj::Field(index) => (0, index),
            Proj::Index(reg) => (1, reg),
            Proj::Key(reg) => (2, reg),
            Proj::Slice(reg) => (3, reg),
            Proj::Payload(variant, field) => {
                self.u8(4);
                self.u32(variant);
                self.u32(field);
                return;
            }
        };
        self.u8(tag);
        self.u32(value);
    }

    fn capture_src(&mut self, capture: CaptureSrc) {
        match capture {
            CaptureSrc::Shared(root) => {
                self.u8(0);
                self.root(root);
            }
            CaptureSrc::Boxed(root) => {
                self.u8(1);
                self.root(root);
            }
            CaptureSrc::Snapshot(operand) => {
                self.u8(2);
                self.operand(operand);
            }
        }
    }

    fn writeback(&mut self, writeback: &Writeback) {
        self.u32(writeback.param);
        self.operand(writeback.source);
        self.ownership(writeback.ownership);
        self.span(writeback.span);
        self.u32(writeback.return_plan);
    }

    fn cleanup(&mut self, plan: &CleanupPlan) {
        self.seq(&plan.vacancies, |writer, place| writer.place(*place));
        self.seq(&plan.entries, |writer, drop| {
            writer.u32(drop.slot);
            writer.seq(&drop.moved, |writer, path| {
                writer.seq(path, |writer, index| writer.u32(*index));
            });
            writer.bool(drop.holds_resource);
        });
        match plan.kind {
            PlanKind::Scope => self.u8(0),
            PlanKind::PendingCall { resume } => {
                self.u8(1);
                self.u32(resume);
            }
        }
        self.option(plan.retiring.as_ref(), |writer, reg| writer.u32(*reg));
    }

    fn callee(&mut self, callee: Callee) {
        match callee {
            Callee::Fn(id) => {
                self.u8(0);
                self.u32(id.0);
            }
            Callee::Dictionary(index) => {
                self.u8(1);
                self.u32(index);
            }
            Callee::Builtin(id) => {
                self.u8(2);
                self.builtin(id);
            }
            Callee::Struct(id) => {
                self.u8(3);
                self.u32(id.0);
            }
            Callee::Variant(id, variant) => {
                self.u8(4);
                self.u32(id.0);
                self.u32(variant);
            }
            Callee::Value(reg) => {
                self.u8(5);
                self.u32(reg);
            }
            Callee::Bound(dictionary, index) => {
                self.u8(6);
                self.u32(dictionary);
                self.u32(index);
            }
        }
    }

    fn op(&mut self, op: Op) {
        self.instruction = Some((self.bytes.len(), None));
        self.op_fields(op);
        self.instruction = None;
    }

    instructions!(write_op);

    #[cfg(not(target_family = "wasm"))]
    fn declaration(&mut self, declaration: &Declaration) {
        self.str(&declaration.name);
        self.str(&declaration.artifact);
        self.str(&declaration.world);
        self.seq(&declaration.imports, Self::function);
        self.seq(&declaration.functions, Self::function);
        self.seq(&declaration.resources, |writer, resource| {
            writer.len(resource.member);
            writer.str(&resource.name);
            writer.seq(&resource.methods, Self::function);
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn function(&mut self, function: &Function) {
        self.len(function.member);
        self.str(&function.name);
        self.seq(&function.params, Self::wit);
        self.wit(&function.result);
    }

    #[cfg(not(target_family = "wasm"))]
    fn wit(&mut self, wit: &Wit) {
        match wit {
            Wit::Bool => self.u8(0),
            Wit::Int(kind) => {
                self.u8(1);
                self.int_kind(*kind);
            }
            Wit::F32 => self.u8(2),
            Wit::F64 => self.u8(3),
            Wit::Float => self.u8(4),
            Wit::Text => self.u8(5),
            Wit::Bytes => self.u8(6),
            Wit::Unit => self.u8(7),
            Wit::List(item) => {
                self.u8(8);
                self.wit(item);
            }
            Wit::Option(item) => {
                self.u8(9);
                self.wit(item);
            }
            Wit::Result(ok, error) => {
                self.u8(10);
                self.wit(ok);
                self.wit(error);
            }
            Wit::Tuple(items) => {
                self.u8(11);
                self.seq(items, Self::wit);
            }
            Wit::Own(name) => {
                self.u8(12);
                self.str(name);
            }
            Wit::Borrow(name) => {
                self.u8(13);
                self.str(name);
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn binding(&mut self, binding: &Binding) {
        self.str(&binding.name);
        self.str(&binding.library);
        let class = crate::foreign::evidence::EvidenceClass::ALL
            .iter()
            .position(|known| *known == binding.class)
            .expect("every evidence class is listed");
        self.u8(class as u8);
        self.u8(match binding.affinity {
            crate::foreign::binding::Affinity::Any => 0,
            crate::foreign::binding::Affinity::Loader => 1,
        });
        self.option(binding.twin.as_ref(), |writer, twin| writer.str(twin));
        self.seq(&binding.resources, |writer, resource| {
            writer.str(&resource.name);
            writer.str(&resource.cleanup);
            writer.bool(resource.transfer);
        });
        self.seq(&binding.functions, |writer, function| {
            writer.str(&function.name);
            writer.str(&function.symbol);
            writer.seq(&function.params, Self::cross);
            match &function.returns {
                Returns::Value(scalar) => {
                    writer.u8(0);
                    writer.option(scalar.as_ref(), |writer, scalar| writer.scalar(*scalar));
                }
                Returns::Status => writer.u8(1),
                Returns::SizeOrError => writer.u8(2),
                Returns::Handle => writer.u8(3),
                Returns::NullableHandle => writer.u8(4),
            }
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn scalar(&mut self, scalar: Scalar) {
        match scalar {
            Scalar::Bool => self.u8(0),
            Scalar::Int(kind) => {
                self.u8(1);
                self.int_kind(kind);
            }
            Scalar::Float => self.u8(2),
            Scalar::F32 => self.u8(3),
            Scalar::F64 => self.u8(4),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn cross(&mut self, cross: &Cross) {
        match cross {
            Cross::Scalar(scalar) => {
                self.u8(0);
                self.scalar(*scalar);
            }
            Cross::View { writable } => {
                self.u8(1);
                self.bool(*writable);
            }
            Cross::Text => self.u8(2),
            Cross::Handle => self.u8(3),
            Cross::Callback(Callback {
                params,
                result,
                abort,
            }) => {
                self.u8(4);
                self.seq(params, |writer, scalar| writer.scalar(*scalar));
                self.option(result.as_ref(), |writer, scalar| writer.scalar(*scalar));
                self.i64(*abort);
            }
        }
    }
}
