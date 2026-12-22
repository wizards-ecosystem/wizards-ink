use std::collections::HashMap;
#[cfg(not(target_family = "wasm"))]
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
use crate::code::{BindingSite, ComponentSite};
use crate::code::{
    Body, BodyId, BoundCallDecl, BuiltinDeclaration, Callee, CaptureDecl, CaptureSrc,
    CaptureStorage, CleanupDrop, CleanupPlan, ConformanceDecl, Decomposition, DictionaryCallDecl,
    FailureDeclaration, FailureMetadata, FailureProbe, FailureProbePhase, FailureSite,
    FailureSiteId, FailureSiteKind, Frame, MAX_TYPE_DEPTH, Mode, Number, Numeric, Op, Operand,
    OwnershipClass, ParamDecl, ParamMode, Place, PlanKind, Program, Proj, Reg, Root, Shape, Type,
    TypeId, Types, Typing, Writeback, conformance_slots, instructions,
};
use crate::expr::{Align, FmtKind, FormatSpec, MAX_FORMAT_COUNT};
use crate::foreign::binding::{Affinity, Binding, Callback, Cross, Returns, Scalar};
use crate::foreign::declaration::{Declaration, Function, Resource, Wit};
use crate::foreign::evidence::EvidenceClass;
use crate::ids::{
    BuiltinId, Close, ClosureId, ConstId, EnumId, FnId, ItemId, MainAbi, MainEntry, ModuleId,
    StructId,
};
use crate::language;
use crate::language::std_modules;
use crate::numeric::{FixedInt, FloatKind, IntKind, NumKind, NumOp, RawFloat};
use crate::run_world::{Locations, RunDomains, RunEnum, RunFn, RunStruct, RunWorld};
use crate::span::Span;

use super::{
    Catalogue, FIRST_LEVEL, FORMAT_VERSION, ImageError, MAGIC, MAX_BODY_REGISTERS,
    MAX_FOREIGN_TYPE_DEPTH, MAX_GENERICS, MAX_IMAGE_BYTES, VerifierSize,
};

type Read<T> = Result<T, ImageError>;

#[cfg(not(target_family = "wasm"))]
pub(super) fn declarations(bytes: &[u8]) -> Read<super::Declarations> {
    let mut reader = Reader {
        bytes,
        at: 0,
        builtins: Vec::new(),
        size: VerifierSize::default(),
        types: Types::default(),
        table: 0,
        next_type: 0,
    };
    if bytes.len() > MAX_IMAGE_BYTES {
        return reader.fail("the declarations are larger than the format allows");
    }
    if reader.take(super::DECLARATIONS_MAGIC.len())? != super::DECLARATIONS_MAGIC {
        return Err(ImageError::Malformed {
            offset: 0,
            reason: "the bytes do not begin with declaration magic",
        });
    }
    let modules = reader.seq(4, Reader::str)?;
    let components = reader.seq(8, |reader| {
        Ok(ComponentSite {
            module: ModuleId(reader.u32()?),
            item: reader.u32()?,
            declaration: Arc::new(reader.declaration()?),
        })
    })?;
    let bindings = reader.seq(8, |reader| {
        Ok(BindingSite {
            module: ModuleId(reader.u32()?),
            item: reader.u32()?,
            binding: Arc::new(reader.binding()?),
        })
    })?;
    if reader.at != bytes.len() {
        return reader.fail("bytes follow the declarations");
    }
    super::declaration_sites(&modules, &bindings, &components).map_err(|reason| {
        ImageError::Malformed {
            offset: reader.at,
            reason,
        }
    })?;
    Ok(super::Declarations {
        modules,
        bindings,
        components,
    })
}

trait Decode: Sized {
    fn decode(reader: &mut Reader<'_>) -> Read<Self>;
}

macro_rules! decode_as {
    ($($ty:ty => |$reader:ident| $read:expr;)*) => {
        $(impl Decode for $ty {
            fn decode($reader: &mut Reader<'_>) -> Read<Self> {
                $read
            }
        })*
    };
}

decode_as! {
    u32 => |reader| reader.u32();
    i64 => |reader| reader.i64();
    f64 => |reader| reader.u64().map(f64::from_bits);
    bool => |reader| reader.bool();
    FnId => |reader| reader.u32().map(FnId);
    StructId => |reader| reader.u32().map(StructId);
    EnumId => |reader| reader.u32().map(EnumId);
    ConstId => |reader| reader.u32().map(ConstId);
    BodyId => |reader| reader.u32().map(BodyId);
    BuiltinId => |reader| reader.builtin();
    Operand => |reader| reader.operand();
    Place => |reader| reader.place();
    Root => |reader| reader.root();
    Numeric => |reader| reader.numeric();
    Callee => |reader| reader.callee();
    OwnershipClass => |reader| reader.ownership();
    Option<u32> => |reader| reader.option(Reader::u32);
}

macro_rules! read_op {
    ($($(#[$doc:meta])* $code:literal $name:ident $(($($field:ident: $ty:ty),*))?,)*) => {
        fn op(&mut self) -> Read<Op> {
            Ok(match self.u8()? {
                $($code => Op::$name $(($(<$ty as Decode>::decode(self)?),*))?,)*
                _ => {
                    self.at -= 1;
                    return self.fail("a tag names a known variant");
                }
            })
        }
    };
}

struct Reader<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
    /// The image's builtin table, and whether anything named each entry.
    builtins: Vec<(BuiltinDeclaration, bool)>,
    size: VerifierSize,
    /// The image's type table, then what reading derives from it.
    types: Types,
    /// How many entries the image's own table has, which its type ids index.
    table: u32,
    next_type: u32,
}

fn in_type_order(types: &Types, id: TypeId, next: &mut u32) -> bool {
    if id.0 < *next {
        return true;
    }
    for part in types.shape(id).components() {
        if !in_type_order(types, part, next) {
            return false;
        }
    }
    if id.0 != *next {
        return false;
    }
    *next += 1;
    true
}

#[expect(
    clippy::too_many_lines,
    reason = "one read per section, in the format's order"
)]
pub(super) fn image(bytes: &[u8], catalogue: &Catalogue) -> Read<Program> {
    let mut reader = Reader {
        bytes,
        at: 0,
        builtins: Vec::new(),
        size: VerifierSize::default(),
        types: Types::default(),
        table: 0,
        next_type: 0,
    };
    if bytes.len() > MAX_IMAGE_BYTES {
        return reader.fail("the image is larger than the format allows");
    }
    if reader.take(MAGIC.len())? != MAGIC {
        return Err(ImageError::Malformed {
            offset: 0,
            reason: "the bytes do not begin with the WIR-M image magic",
        });
    }
    let version = reader.u32()?;
    if version != FORMAT_VERSION {
        return Err(ImageError::UnknownVersion(version));
    }
    let level = reader.str()?;
    if level != FIRST_LEVEL {
        return Err(ImageError::UnknownLevel(level));
    }
    reader.builtin_table()?;
    reader.type_table()?;
    let mut world = reader.world(catalogue)?;
    let bodies = reader.seq(1, Reader::body)?;
    let (fns, run_fns) = reader
        .seq(5, |reader| {
            let id = reader.u32()?;
            let site = reader.item()?;
            let instance = reader.u32()?;
            let Some(body) = bodies.get(id as usize) else {
                return reader.fail("a function names an existing body");
            };
            let info = RunFn {
                name: body.name.clone(),
                module: body.module,
                site,
                instance,
                span: body.span,
            };
            Ok((BodyId(id), info))
        })?
        .into_iter()
        .unzip();
    world.fns = run_fns;
    let tests = reader.seq(4, |reader| reader.u32().map(BodyId))?;
    let consts = reader.seq(4, |reader| reader.u32().map(BodyId))?;
    let main = reader.option(|reader| {
        let function = FnId(reader.u32()?);
        let abi = match reader.tag(2)? {
            0 => MainAbi::Ambient,
            _ => MainAbi::RootCaps,
        };
        Ok(MainEntry { function, abi })
    })?;
    let strings = reader.seq(4, Reader::str)?;
    let numbers = reader.seq(10, Reader::number)?;
    let specs = reader.seq(7, Reader::spec)?;
    let paths = reader.seq(4, |reader| reader.seq(5, Reader::proj))?;
    let captures = reader.seq(4, |reader| reader.seq(5, Reader::capture_src))?;
    let writebacks = reader.seq(4, |reader| reader.seq(23, Reader::writeback))?;
    let cleanups = reader.seq(10, Reader::cleanup)?;
    let decompositions = reader.seq(8, |reader| {
        Ok(Decomposition {
            nominal: StructId(reader.u32()?),
            fields: reader.seq(1, Reader::ownership)?,
        })
    })?;
    let dictionary_calls = reader.seq(8, |reader| {
        Ok(DictionaryCallDecl {
            function: FnId(reader.u32()?),
            params: reader.seq(2, Reader::param)?,
        })
    })?;
    let bound_calls = reader.seq(20, |reader| {
        Ok(BoundCallDecl {
            params: reader.seq(2, Reader::param)?,
            interface: reader.u32()?,
            types: reader.seq(4, Reader::declared_type)?,
            result: reader.declared_type()?,
            arms: reader.seq(4, Reader::u32)?,
        })
    })?;
    let conformances = reader.seq(13, |reader| {
        Ok(ConformanceDecl {
            interface: reader.option(Reader::u32)?,
            generics: reader.generics()?,
            args: reader.seq(4, Reader::declared_type)?,
            witnesses: reader.seq(8, |reader| {
                Ok((reader.u32()?, reader.seq(4, Reader::declared_type)?))
            })?,
        })
    })?;
    if reader.next_type != reader.table {
        return reader.fail("every entry of the type table is named");
    }
    let conformance_slots = conformance_slots(&conformances);
    let closures = reader.seq(13, |reader| {
        let module = reader.u32()?;
        let site = reader.closure_id()?;
        let instance = reader.u32()?;
        Ok(((module, site, instance), BodyId(reader.u32()?)))
    })?;
    if !closures.windows(2).all(|pair| pair[0].0 < pair[1].0) {
        return reader.fail("closure sites are strictly ascending");
    }
    let components = reader.seq(8, |reader| {
        Ok((
            ModuleId(reader.u32()?),
            reader.u32()?,
            reader.declaration()?,
        ))
    })?;
    let bindings = reader.seq(8, |reader| {
        Ok((ModuleId(reader.u32()?), reader.u32()?, reader.binding()?))
    })?;
    let mut sites: Vec<(u32, u32)> = bindings
        .iter()
        .map(|(module, item, _)| (module.0, *item))
        .collect();
    sites.sort_unstable();
    if sites.windows(2).any(|pair| pair[0] == pair[1]) {
        return reader.fail("each binding declaration has its own module and item");
    }
    #[cfg(target_family = "wasm")]
    if !components.is_empty() || !bindings.is_empty() {
        return reader.fail("a component or binding declaration needs a host that loads them");
    }
    let locations = reader.seq(8, |reader| Ok((reader.str()?, reader.str()?)))?;
    if reader.at != bytes.len() {
        return reader.fail("bytes follow the image");
    }
    if reader.builtins.iter().any(|(_, used)| !used) {
        return reader.fail("every entry of the builtin table is named");
    }
    world.builtins = reader
        .builtins
        .iter()
        .map(|(builtin, _)| *builtin)
        .collect();
    if !world.index_sites() {
        return reader.fail("each function has its own site");
    }
    let program = Program {
        types: std::mem::take(&mut reader.types),
        bodies,
        decompositions,
        dictionary_calls,
        bound_calls,
        conformances,
        conformance_slots,
        fns,
        tests,
        consts,
        strings,
        numbers,
        specs,
        paths,
        captures,
        writebacks,
        cleanups,
        closure_bodies: closures.into_iter().collect::<HashMap<_, _>>(),
        world,
        main,
        #[cfg(not(target_family = "wasm"))]
        components: components
            .into_iter()
            .map(|(module, item, declaration)| ComponentSite {
                module,
                item,
                declaration: Arc::new(declaration),
            })
            .collect(),
        #[cfg(not(target_family = "wasm"))]
        bindings: bindings
            .into_iter()
            .map(|(module, item, binding)| BindingSite {
                module,
                item,
                binding: Arc::new(binding),
            })
            .collect(),
        locations: Locations::from_parts(locations),
        ..Program::default()
    };
    references(&program).map_err(|reason| ImageError::Malformed {
        offset: bytes.len(),
        reason,
    })?;
    Ok(program)
}

#[cfg(not(target_family = "wasm"))]
fn foreign_modules(program: &Program) -> impl Iterator<Item = ModuleId> {
    program
        .components
        .iter()
        .map(|site| site.module)
        .chain(program.bindings.iter().map(|site| site.module))
}

#[cfg(target_family = "wasm")]
fn foreign_modules(_: &Program) -> impl Iterator<Item = ModuleId> {
    std::iter::empty()
}

/// What the verifier takes on trust from the compiler and an image must prove: every name
/// resolves in its table, and every span renders inside its module's source.
#[expect(
    clippy::too_many_lines,
    reason = "one check per table an image can name into"
)]
fn references(program: &Program) -> Result<(), &'static str> {
    let world = &program.world;
    let require = |valid: bool, reason| if valid { Ok(()) } else { Err(reason) };
    require(
        world.modules.len() == std_modules() + program.locations.len(),
        "every module after the standard ones has a location",
    )?;
    let structs = world.structs.len();
    let enums = world.enums.len();
    let struct_id = |id: StructId| (id.0 as usize) < structs;
    let variant = |id: EnumId, variant: u32| {
        world
            .enums
            .get(id.0 as usize)
            .is_some_and(|info| (variant as usize) < info.payloads.len())
    };
    require(
        [world.range, world.caps, world.utf8_error]
            .into_iter()
            .all(struct_id)
            && [
                world.option,
                world.result,
                world.parse_error,
                world.fs_error,
                world.desc,
                world.fault_kind,
            ]
            .into_iter()
            .all(|id| (id.0 as usize) < enums),
        "the prelude's types are in the type tables",
    )?;
    require(
        world.structs.iter().all(|info| match info.close {
            Some(Close::Fn(id)) => (id.0 as usize) < program.fns.len(),
            _ => true,
        }),
        "a resource closes through an existing function",
    )?;
    require(
        program
            .main
            .is_none_or(|main| (main.function.0 as usize) < program.fns.len()),
        "the entry is an existing function",
    )?;
    require(
        program
            .decompositions
            .iter()
            .all(|decomposition| struct_id(decomposition.nominal)),
        "a decomposition names an existing struct",
    )?;
    let module = |id: ModuleId| (id.0 as usize) < world.modules.len();
    require(
        program
            .closure_bodies
            .keys()
            .all(|(id, _, _)| module(ModuleId(*id)))
            && foreign_modules(program).all(module),
        "a site names an existing module",
    )?;
    let located = |id: ModuleId, span: Span| program.locations.locatable(id, span);
    require(
        program.types.shapes().iter().all(|shape| match shape {
            Shape::Struct(id, args) => world
                .structs
                .get(id.0 as usize)
                .is_some_and(|info| args.len() == info.generics as usize),
            Shape::Enum(id, args) => world
                .enums
                .get(id.0 as usize)
                .is_some_and(|info| args.len() == info.generics as usize),
            _ => true,
        }),
        "a type names an existing declaration at its type parameters",
    )?;
    for body in &program.bodies {
        require(
            located(body.module, body.span)
                && body.spans.iter().all(|&span| located(body.module, span)),
            "a body's spans lie in its module's source",
        )?;
        if let Some(metadata) = &body.failure_metadata {
            require(
                metadata.sites.iter().all(|site| match site.origin {
                    FailureSite::Source { module, span } => located(module, span),
                    FailureSite::HostEntry => true,
                }),
                "a failure site lies in its module's source",
            )?;
        }
        for op in &body.code {
            let valid = match *op {
                Op::StructCtorRef(_, id) | Op::Call(_, Callee::Struct(id), ..) => struct_id(id),
                Op::VariantRef(_, id, index)
                | Op::IsVariant(_, _, id, index)
                | Op::Call(_, Callee::Variant(id, index), ..) => variant(id, index),
                Op::Number(_, index) => (index as usize) < program.numbers.len(),
                _ => true,
            };
            require(valid, "an instruction names an existing type or number")?;
            if let Op::Call(.., writebacks) = *op {
                require(
                    program
                        .writebacks
                        .get(writebacks as usize)
                        .is_some_and(|writebacks| {
                            writebacks
                                .iter()
                                .all(|writeback| located(body.module, writeback.span))
                        }),
                    "a call's writebacks exist and lie in its module's source",
                )?;
            }
        }
    }
    Ok(())
}

impl Reader<'_> {
    fn fail<T>(&self, reason: &'static str) -> Read<T> {
        Err(ImageError::Malformed {
            offset: self.at,
            reason,
        })
    }

    fn take(&mut self, count: usize) -> Read<&[u8]> {
        if self.bytes.len() - self.at < count {
            return self.fail("the image ends early");
        }
        let taken = &self.bytes[self.at..self.at + count];
        self.at += count;
        Ok(taken)
    }

    fn u8(&mut self) -> Read<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Read<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Read<u64> {
        let bytes = self.take(8)?;
        let mut word = [0; 8];
        word.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(word))
    }

    fn i64(&mut self) -> Read<i64> {
        self.u64().map(|word| word as i64)
    }

    /// A tag below `count`.
    fn tag(&mut self, count: u8) -> Read<u8> {
        let tag = self.u8()?;
        if tag < count {
            Ok(tag)
        } else {
            self.at -= 1;
            self.fail("a tag names a known variant")
        }
    }

    fn bool(&mut self) -> Read<bool> {
        Ok(self.tag(2)? == 1)
    }

    /// A count whose elements, each at least `least` bytes, fit in what remains.
    fn count(&mut self, least: usize) -> Read<usize> {
        let count = self.u32()? as usize;
        if count.saturating_mul(least) > self.bytes.len() - self.at {
            self.at -= 4;
            return self.fail("a count exceeds the bytes that remain");
        }
        Ok(count)
    }

    /// Reserves no more memory than the bytes that remain; a count that overstates them grows as it decodes.
    fn seq<T>(&mut self, least: usize, mut each: impl FnMut(&mut Self) -> Read<T>) -> Read<Vec<T>> {
        let count = self.count(least)?;
        let remaining = self.bytes.len() - self.at;
        let mut items = Vec::with_capacity(count.min(remaining / size_of::<T>().max(1)));
        for _ in 0..count {
            items.push(each(self)?);
        }
        Ok(items)
    }

    fn option<T>(&mut self, each: impl FnOnce(&mut Self) -> Read<T>) -> Read<Option<T>> {
        if self.bool()? {
            each(self).map(Some)
        } else {
            Ok(None)
        }
    }

    fn str(&mut self) -> Read<String> {
        let count = self.count(1)?;
        let start = self.at;
        let bytes = self.take(count)?;
        match std::str::from_utf8(bytes) {
            Ok(text) => Ok(text.to_string()),
            Err(_) => Err(ImageError::Malformed {
                offset: start,
                reason: "a string is UTF-8",
            }),
        }
    }

    fn span(&mut self) -> Read<Span> {
        Ok(Span::new(self.u32()?, self.u32()?))
    }

    fn builtin_table(&mut self) -> Read<()> {
        let count = self.count(4)?;
        let mut previous: Option<String> = None;
        for _ in 0..count {
            let signature = self.str()?;
            if previous
                .as_ref()
                .is_some_and(|previous| *previous >= signature)
            {
                return self.fail("the builtin table is in ascending signature order");
            }
            let Some((index, row)) = language::by_signature(&signature) else {
                return Err(ImageError::UnknownBuiltin(signature));
            };
            let id = BuiltinId(index as u32);
            self.builtins.push((BuiltinDeclaration { id, row }, false));
            previous = Some(signature);
        }
        Ok(())
    }

    fn builtin(&mut self) -> Read<BuiltinId> {
        let index = self.u32()?;
        let Some((_, used)) = self.builtins.get_mut(index as usize) else {
            self.at -= 4;
            return self.fail("a builtin index names an entry of the builtin table");
        };
        *used = true;
        Ok(BuiltinId(index))
    }

    /// The image's type table: each entry once, its components before it.
    fn type_table(&mut self) -> Read<()> {
        let count = self.count(1)?;
        for index in 0..count {
            let shape = match self.tag(23)? {
                0 => Shape::Never,
                1 => Shape::Int,
                2 => Shape::Float,
                3 => match self.int_kind()? {
                    IntKind::I64 => return self.fail("an Int is not a fixed-width domain"),
                    kind => Shape::Fixed(kind),
                },
                4 => Shape::Raw(self.float_kind()?),
                5 => Shape::Bool,
                6 => Shape::Unit,
                7 => Shape::Str,
                8 => Shape::Bytes,
                9 => Shape::List(self.component()?),
                10 => Shape::Map(self.component()?, self.component()?),
                11 => Shape::Set(self.component()?),
                12 => Shape::Deque(self.component()?),
                13 => Shape::Heap(self.component()?),
                14 => Shape::Tuple(self.seq(4, Reader::component)?),
                15 => Shape::Struct(StructId(self.u32()?), self.seq(4, Reader::component)?),
                16 => Shape::Enum(EnumId(self.u32()?), self.seq(4, Reader::component)?),
                17 => Shape::Closure(self.seq(4, Reader::component)?, self.component()?),
                18 => Shape::Callable(self.seq(4, Reader::component)?, self.component()?),
                19 => Shape::Task(self.component()?),
                20 => Shape::Chan(self.component()?),
                21 => Shape::Param(self.u32()?),
                _ => Shape::Dict(self.u32()?, self.seq(4, Reader::component)?),
            };
            let id = self.types.intern(shape);
            if id != TypeId(index as u32) {
                return self.fail("each type is in the table once");
            }
            if self.types.depth(id) > MAX_TYPE_DEPTH {
                return self.fail("a type nests within the format's limit");
            }
            self.table += 1;
        }
        Ok(())
    }

    /// A type an entry names, which precedes it and is no closure.
    fn component(&mut self) -> Read<TypeId> {
        let id = self.u32()?;
        if id >= self.table {
            self.at -= 4;
            return self.fail("a type's components precede it in the table");
        }
        if matches!(self.types.get(TypeId(id)), Some(Shape::Closure(..))) {
            self.at -= 4;
            return self.fail("a closure type is no part of another type");
        }
        Ok(TypeId(id))
    }

    /// A count of type parameters, within the format's limit.
    fn generics(&mut self) -> Read<u32> {
        let generics = self.u32()?;
        if generics > MAX_GENERICS {
            self.at -= 4;
            return self.fail("type parameters are within the format's limit");
        }
        Ok(generics)
    }

    fn type_id(&mut self) -> Read<TypeId> {
        let id = self.u32()?;
        if id >= self.table {
            self.at -= 4;
            return self.fail("a type id names an entry of the type table");
        }
        if !in_type_order(&self.types, TypeId(id), &mut self.next_type) {
            self.at -= 4;
            return self.fail("types are numbered in order of first use, components first");
        }
        Ok(TypeId(id))
    }

    fn declared_type(&mut self) -> Read<TypeId> {
        let id = self.type_id()?;
        if matches!(self.types.get(id), Some(Shape::Closure(..))) {
            self.at -= 4;
            return self.fail("a declaration's type is not a closure");
        }
        Ok(id)
    }

    fn world(&mut self, catalogue: &Catalogue) -> Read<RunWorld> {
        let modules = self.seq(4, Reader::str)?;
        let structs = self.seq(13, |reader| {
            let name = reader.str()?;
            let generics = reader.generics()?;
            let (fields, field_types) = reader
                .seq(8, |reader| Ok((reader.str()?, reader.declared_type()?)))?
                .into_iter()
                .unzip();
            let close = reader.option(|reader| match reader.tag(2)? {
                0 => Ok(Close::Fn(FnId(reader.u32()?))),
                _ => Ok(Close::Builtin(reader.builtin()?)),
            })?;
            Ok(RunStruct {
                name,
                generics,
                fields,
                field_types,
                close,
            })
        })?;
        let enums = self.seq(16, |reader| {
            let name = reader.str()?;
            let generics = reader.generics()?;
            let (variants, payloads) = reader
                .seq(8, |reader| {
                    Ok((reader.str()?, reader.seq(4, Reader::declared_type)?))
                })?
                .into_iter()
                .unzip();
            let labels = reader.seq(4, |reader| reader.seq(4, Reader::str))?;
            Ok(RunEnum {
                name,
                generics,
                variants,
                payloads,
                labels,
            })
        })?;
        let leads = structs.len() >= catalogue.structs.len()
            && structs
                .iter()
                .zip(&catalogue.structs)
                .all(|(info, name)| info.name == *name)
            && enums.len() >= catalogue.enums.len()
            && enums
                .iter()
                .zip(&catalogue.enums)
                .all(|(info, (name, variants))| info.name == *name && info.variants == *variants);
        if !leads {
            return self.fail("the type tables begin with this toolchain's built-in types");
        }
        let (built_structs, built_enums) = crate::types::catalogue::world(&mut self.types);
        let declared = structs.iter().zip(&built_structs).all(|(info, built)| {
            info.generics == built.generics && info.field_types == built.field_types
        }) && enums.iter().zip(&built_enums).all(|(info, built)| {
            info.generics == built.generics && info.payloads == built.payloads
        });
        let within = |generics: u32, ty: &TypeId| self.types.params(*ty) <= generics;
        let parameters = structs
            .iter()
            .all(|info| info.field_types.iter().all(|ty| within(info.generics, ty)))
            && enums.iter().all(|info| {
                info.payloads
                    .iter()
                    .flatten()
                    .all(|ty| within(info.generics, ty))
            });
        if !declared || !parameters {
            return self.fail(
                "a declaration's field types name only its type parameters, and the built-in ones are this toolchain's",
            );
        }
        let mut world = RunWorld {
            modules,
            structs,
            enums,
            ..RunWorld::default()
        };
        world.range = StructId(self.u32()?);
        world.caps = StructId(self.u32()?);
        world.utf8_error = StructId(self.u32()?);
        world.option = EnumId(self.u32()?);
        world.result = EnumId(self.u32()?);
        world.parse_error = EnumId(self.u32()?);
        world.fs_error = EnumId(self.u32()?);
        world.desc = EnumId(self.u32()?);
        world.fault_kind = EnumId(self.u32()?);
        world.domains = self.option(|reader| {
            Ok(RunDomains {
                arena: StructId(reader.u32()?),
                graph: StructId(reader.u32()?),
            })
        })?;
        if (world.range, world.caps, world.utf8_error)
            != (
                crate::prelude::RANGE,
                crate::prelude::CAPS,
                crate::prelude::UTF8_ERROR,
            )
            || (
                world.option,
                world.result,
                world.parse_error,
                world.fs_error,
                world.desc,
                world.fault_kind,
            ) != (
                crate::prelude::OPTION,
                crate::prelude::RESULT,
                crate::prelude::PARSE_ERROR,
                crate::prelude::FS_ERROR,
                crate::prelude::DESC,
                crate::prelude::FAULT_KIND,
            )
        {
            return self.fail("the prelude's type ids are this toolchain's");
        }
        if let Some(domains) = world.domains
            && !crate::types::catalogue::holds_domains(&mut self.types, &world.structs, domains)
        {
            return self.fail("the image's domains are the prelude's Arena and Graph");
        }
        Ok(world)
    }

    fn item(&mut self) -> Read<ItemId> {
        match self.tag(2)? {
            0 => Ok(ItemId::Main),
            _ => Ok(ItemId::Item(self.u32()?)),
        }
    }

    fn closure_id(&mut self) -> Read<ClosureId> {
        let owner = self.item()?;
        Ok(ClosureId::new(owner, self.u32()?))
    }

    fn module(&mut self) -> Read<ModuleId> {
        self.u32().map(ModuleId)
    }

    fn body(&mut self) -> Read<Body> {
        let failure_metadata = self.option(Reader::failure_metadata)?;
        let name = self.str()?;
        let module = self.module()?;
        let span = self.span()?;
        let site =
            self.option(|reader| Ok((reader.module()?, reader.closure_id()?, reader.u32()?)))?;
        let generics = self.generics()?;
        let params = self.seq(2, Reader::param)?;
        let captures = self.seq(2, |reader| {
            let storage = match reader.tag(2)? {
                0 => CaptureStorage::Cell,
                _ => CaptureStorage::Snapshot,
            };
            Ok(CaptureDecl {
                storage,
                ownership: reader.ownership()?,
                ty: reader.type_id()?,
            })
        })?;
        let registers = self.u32()?;
        if registers > MAX_BODY_REGISTERS {
            self.at -= 4;
            return self.fail("a body's registers are within the format's limit");
        }
        let persistent = self.u32()?;
        if persistent > registers {
            self.at -= 4;
            return self.fail("a body's persistent locals are among its registers");
        }
        let entry = self.seq(5, Reader::ty)?;
        if entry.len() != params.len().max(persistent as usize) {
            return self.fail("a body's entry types its parameters and persistent locals");
        }
        let result = self.type_id()?;
        let result_ownership = self.seq(1, Reader::ownership)?;
        let unwind = self.seq(4, Reader::u32)?;
        let reuse_capacity = self.u32()?;
        let (cells, cell_types) = self
            .seq(8, |reader| Ok((reader.u32()?, reader.type_id()?)))?
            .into_iter()
            .unzip();
        let instructions = self.u32()?;
        self.at -= 4;
        if !self.size.instructions(registers, instructions as usize) {
            return self.fail("a body's instructions are within the format's limits");
        }
        let code = self.seq(1, Reader::op)?;
        let spans = self.seq(8, Reader::span)?;
        let mut annotations = vec![None; code.len()];
        let mut next = 0;
        for (pc, ty) in self.seq(8, |reader| Ok((reader.u32()?, reader.type_id()?)))? {
            let Some(annotation) = annotations.get_mut(pc as usize).filter(|_| pc >= next) else {
                return self.fail("annotations name ascending instructions of their body");
            };
            *annotation = Some(ty);
            next = pc + 1;
        }
        let frames = self.seq(5, |reader| {
            let pc = reader.u32()?;
            let registers = match reader.tag(2)? {
                0 => Some(reader.seq(9, |reader| Ok((reader.u32()?, reader.ty()?)))?),
                _ => None,
            };
            Ok(Frame { pc, registers })
        })?;
        let framed = frames.windows(2).all(|pair| pair[0].pc < pair[1].pc)
            && frames.iter().all(|frame| {
                (frame.pc as usize) < code.len()
                    && frame.registers.iter().all(|typed| {
                        typed.windows(2).all(|pair| pair[0].0 < pair[1].0)
                            && typed.iter().all(|&(reg, _)| reg < registers)
                    })
            });
        if !framed {
            return self
                .fail("frames name ascending instructions and the registers that are not void");
        }
        if !self.size.frames(&frames) {
            return self.fail("a body's frames are within the format's limits");
        }
        let retires_argument = self.bool()?;
        let shadows = self.seq(4, Reader::u32)?;
        let shadow_start = self.u32()?;
        let shadow_end = self.u32()?;
        let shadow_cleanups = self.seq(4, Reader::u32)?;
        let holds_channels = self.bool()?;
        Ok(Body {
            failure_metadata,
            name,
            module,
            span,
            site,
            generics,
            params,
            captures,
            registers,
            persistent,
            entry,
            result,
            result_ownership,
            unwind,
            reuse_capacity,
            cells,
            cell_types,
            code,
            spans,
            annotations,
            frames,
            typing: Typing::default(),
            retires_argument,
            shadows,
            shadow_start,
            shadow_end,
            shadow_cleanups,
            holds_channels,
        })
    }

    fn failure_metadata(&mut self) -> Read<FailureMetadata> {
        let sites = self.seq(2, |reader| {
            let kind = match reader.tag(8)? {
                0 => FailureSiteKind::TryPropagation,
                1 => FailureSiteKind::Panic,
                2 => FailureSiteKind::Assertion,
                3 => FailureSiteKind::HostError,
                4 => FailureSiteKind::Cleanup,
                5 => FailureSiteKind::Cancellation,
                6 => FailureSiteKind::ResourceLimit,
                _ => FailureSiteKind::ChildTaskFailure,
            };
            let origin = match reader.tag(2)? {
                0 => FailureSite::Source {
                    module: reader.module()?,
                    span: reader.span()?,
                },
                _ => FailureSite::HostEntry,
            };
            Ok(FailureDeclaration { kind, origin })
        })?;
        let entry_probes = self.seq(5, Reader::probe)?;
        let instructions = self.seq(4, |reader| reader.seq(5, Reader::probe))?;
        Ok(FailureMetadata {
            sites,
            entry_probes,
            instructions,
        })
    }

    fn probe(&mut self) -> Read<FailureProbe> {
        let site = FailureSiteId(self.u32()?);
        let phase = match self.tag(3)? {
            0 => FailureProbePhase::OutcomeBranch {
                failure_when_taken: self.bool()?,
            },
            1 => FailureProbePhase::Signal,
            _ => FailureProbePhase::Boundary,
        };
        Ok(FailureProbe { site, phase })
    }

    fn param(&mut self) -> Read<ParamDecl> {
        let mode = match self.tag(3)? {
            0 => ParamMode::ByValue,
            1 => ParamMode::Inout,
            _ => ParamMode::Read,
        };
        Ok(ParamDecl {
            mode,
            ownership: self.ownership()?,
        })
    }

    fn ownership(&mut self) -> Read<OwnershipClass> {
        Ok(match self.tag(4)? {
            0 => OwnershipClass::None,
            1 => OwnershipClass::Counted,
            2 => OwnershipClass::Linear,
            _ => OwnershipClass::Resource,
        })
    }

    fn int_kind(&mut self) -> Read<IntKind> {
        let tag = self.tag(IntKind::ALL.len() as u8)?;
        Ok(IntKind::ALL[tag as usize])
    }

    fn float_kind(&mut self) -> Read<FloatKind> {
        Ok(match self.tag(2)? {
            0 => FloatKind::F32,
            _ => FloatKind::F64,
        })
    }

    /// A register's type: owned or lent, never void, which the format does not write.
    fn ty(&mut self) -> Read<Type> {
        match self.u8()? {
            1 => Ok(Type::Owned(self.type_id()?)),
            2 => Ok(Type::Lent(self.type_id()?)),
            _ => {
                self.at -= 1;
                self.fail("a register's type is owned or lent")
            }
        }
    }
    fn num_kind(&mut self) -> Read<NumKind> {
        Ok(match self.tag(2)? {
            0 => NumKind::Int(self.int_kind()?),
            _ => NumKind::Raw(self.float_kind()?),
        })
    }

    fn numeric(&mut self) -> Read<Numeric> {
        const OPS: [NumOp; 12] = [
            NumOp::Add,
            NumOp::Sub,
            NumOp::Mul,
            NumOp::Div,
            NumOp::Rem,
            NumOp::BitAnd,
            NumOp::BitOr,
            NumOp::BitXor,
            NumOp::Shl,
            NumOp::Shr,
            NumOp::Neg,
            NumOp::BitNot,
        ];
        let op = OPS[self.tag(OPS.len() as u8)? as usize];
        Ok(Numeric {
            op,
            kind: self.num_kind()?,
        })
    }

    fn number(&mut self) -> Read<Number> {
        if self.tag(2)? == 0 {
            let kind = self.int_kind()?;
            let low = self.u64()?;
            let high = self.u64()?;
            let bits = (u128::from(high) << 64) | u128::from(low);
            let value = FixedInt::wrap(kind, bits);
            if value.bits() != bits {
                return self.fail("a fixed-width constant has only its domain's bits");
            }
            Ok(Number::Fixed(value))
        } else {
            let kind = self.float_kind()?;
            let bits = self.u64()?;
            let value = RawFloat::from_bits(kind, bits);
            if value.bits() != bits {
                return self.fail("a raw float constant has only its domain's bits");
            }
            Ok(Number::Raw(value))
        }
    }

    fn spec(&mut self) -> Read<FormatSpec> {
        let align = self.option(|reader| {
            Ok(match reader.tag(3)? {
                0 => Align::Left,
                1 => Align::Right,
                _ => Align::Center,
            })
        })?;
        let plus = self.bool()?;
        let zero = self.bool()?;
        let width = self.option(Reader::u32)?;
        let comma = self.bool()?;
        let precision = self.option(Reader::u32)?;
        let kind = self.option(|reader| {
            Ok(match reader.tag(5)? {
                0 => FmtKind::HexLower,
                1 => FmtKind::HexUpper,
                2 => FmtKind::Binary,
                3 => FmtKind::Scientific,
                _ => FmtKind::Percent,
            })
        })?;
        if width.max(precision) > Some(MAX_FORMAT_COUNT) {
            return self.fail("a format's width and precision are at most 65535");
        }
        Ok(FormatSpec {
            align,
            plus,
            zero,
            width,
            comma,
            precision,
            kind,
        })
    }

    fn root(&mut self) -> Read<Root> {
        Ok(match self.tag(2)? {
            0 => Root::Local(self.u32()?),
            _ => Root::Capture(self.u32()?),
        })
    }

    fn place(&mut self) -> Read<Place> {
        Ok(Place {
            root: self.root()?,
            path: self.u32()?,
        })
    }

    fn operand(&mut self) -> Read<Operand> {
        let place = self.place()?;
        let mode = match self.tag(3)? {
            0 => Mode::Copy,
            1 => Mode::Move,
            _ => Mode::Borrow,
        };
        Ok(Operand { place, mode })
    }

    fn proj(&mut self) -> Read<Proj> {
        let tag = self.tag(5)?;
        let value = self.u32()?;
        Ok(match tag {
            0 => Proj::Field(value),
            1 => Proj::Index(value),
            2 => Proj::Key(value),
            3 => Proj::Slice(value),
            _ => Proj::Payload(value, self.u32()?),
        })
    }

    fn capture_src(&mut self) -> Read<CaptureSrc> {
        Ok(match self.tag(3)? {
            0 => CaptureSrc::Shared(self.root()?),
            1 => CaptureSrc::Boxed(self.root()?),
            _ => CaptureSrc::Snapshot(self.operand()?),
        })
    }

    fn writeback(&mut self) -> Read<Writeback> {
        Ok(Writeback {
            param: self.u32()?,
            source: self.operand()?,
            ownership: self.ownership()?,
            span: self.span()?,
            return_plan: self.u32()?,
        })
    }

    fn cleanup(&mut self) -> Read<CleanupPlan> {
        let vacancies = self.seq(9, Reader::place)?;
        let entries = self.seq(9, |reader| {
            Ok(CleanupDrop {
                slot: reader.u32()?,
                moved: reader.seq(4, |reader| reader.seq(4, Reader::u32))?,
                holds_resource: reader.bool()?,
            })
        })?;
        let kind = match self.tag(2)? {
            0 => PlanKind::Scope,
            _ => PlanKind::PendingCall {
                resume: self.u32()?,
            },
        };
        let retiring = self.option(Reader::u32)?;
        Ok(CleanupPlan {
            vacancies,
            entries,
            kind,
            retiring,
        })
    }

    fn callee(&mut self) -> Read<Callee> {
        Ok(match self.tag(7)? {
            0 => Callee::Fn(FnId(self.u32()?)),
            1 => Callee::Dictionary(self.u32()?),
            2 => Callee::Builtin(self.builtin()?),
            3 => Callee::Struct(StructId(self.u32()?)),
            4 => Callee::Variant(EnumId(self.u32()?), self.u32()?),
            5 => Callee::Value(self.u32()?),
            _ => Callee::Bound(self.u32()?, self.u32()?),
        })
    }

    instructions!(read_op);

    fn declaration(&mut self) -> Read<Declaration> {
        let name = self.str()?;
        let artifact = self.str()?;
        let world = self.str()?;
        let imports = self.seq(13, |reader| reader.function(false))?;
        let functions = self.seq(13, |reader| reader.function(true))?;
        let resources = self.seq(12, |reader| {
            let member = reader.u32()? as usize;
            let name = reader.str()?;
            let methods = reader.seq(13, |reader| {
                let method = reader.function(true)?;
                if !matches!(method.params.first(), Some(Wit::Borrow(owner)) if *owner == name) {
                    return reader.fail("a component method borrows its own resource first");
                }
                Ok(method)
            })?;
            Ok(Resource {
                member,
                name,
                methods,
            })
        })?;
        let distinct = |mut members: Vec<usize>| {
            members.sort_unstable();
            members.windows(2).all(|pair| pair[0] != pair[1])
        };
        if !distinct(functions.iter().map(|function| function.member).collect())
            || !distinct(resources.iter().map(|resource| resource.member).collect())
        {
            return self
                .fail("a component declaration names each function and resource member once");
        }
        Ok(Declaration {
            name,
            artifact,
            world,
            imports,
            functions,
            resources,
        })
    }

    fn function(&mut self, export: bool) -> Read<Function> {
        let function = Function {
            member: self.u32()? as usize,
            name: self.str()?,
            params: self.seq(1, |reader| reader.wit(0, export))?,
            result: self.wit(0, export)?,
        };
        if matches!(function.result, Wit::Borrow(_)) {
            return self.fail("a component cannot return a borrowed resource");
        }
        Ok(function)
    }

    fn wit(&mut self, depth: u32, resource: bool) -> Read<Wit> {
        if depth >= MAX_FOREIGN_TYPE_DEPTH {
            return self.fail("a foreign type nests within the format's limit");
        }
        let inner = depth + 1;
        Ok(match self.tag(14)? {
            0 => Wit::Bool,
            1 => Wit::Int(self.int_kind()?),
            2 => Wit::F32,
            3 => Wit::F64,
            4 => Wit::Float,
            5 => Wit::Text,
            6 => Wit::Bytes,
            7 => Wit::Unit,
            8 => Wit::List(Box::new(self.wit(inner, false)?)),
            9 => Wit::Option(Box::new(self.wit(inner, false)?)),
            10 => Wit::Result(
                Box::new(self.wit(inner, false)?),
                Box::new(self.wit(inner, false)?),
            ),
            11 => Wit::Tuple(self.seq(1, |reader| reader.wit(inner, false))?),
            12 if resource => Wit::Own(self.str()?),
            13 if resource => Wit::Borrow(self.str()?),
            _ => return self.fail("a resource crosses only as a whole export parameter or result"),
        })
    }

    fn binding(&mut self) -> Read<Binding> {
        let name = self.str()?;
        let library = self.str()?;
        let class = EvidenceClass::ALL[self.tag(EvidenceClass::ALL.len() as u8)? as usize];
        let affinity = match self.tag(2)? {
            0 => Affinity::Any,
            _ => Affinity::Loader,
        };
        let twin = self.option(Reader::str)?;
        let resources = self.seq(9, |reader| {
            Ok(crate::foreign::binding::Resource {
                name: reader.str()?,
                cleanup: reader.str()?,
                transfer: reader.bool()?,
            })
        })?;
        let functions = self.seq(13, |reader| {
            Ok(crate::foreign::binding::Function {
                name: reader.str()?,
                symbol: reader.str()?,
                params: reader.seq(1, Reader::cross)?,
                returns: match reader.tag(5)? {
                    0 => Returns::Value(reader.option(Reader::scalar)?),
                    1 => Returns::Status,
                    2 => Returns::SizeOrError,
                    3 => Returns::Handle,
                    _ => Returns::NullableHandle,
                },
            })
        })?;
        Ok(Binding {
            name,
            library,
            class,
            affinity,
            twin,
            resources,
            functions,
        })
    }

    fn scalar(&mut self) -> Read<Scalar> {
        Ok(match self.tag(5)? {
            0 => Scalar::Bool,
            1 => Scalar::Int(self.int_kind()?),
            2 => Scalar::Float,
            3 => Scalar::F32,
            _ => Scalar::F64,
        })
    }

    fn cross(&mut self) -> Read<Cross> {
        Ok(match self.tag(5)? {
            0 => Cross::Scalar(self.scalar()?),
            1 => Cross::View {
                writable: self.bool()?,
            },
            2 => Cross::Text,
            3 => Cross::Handle,
            _ => Cross::Callback(Callback {
                params: self.seq(1, Reader::scalar)?,
                result: self.option(Reader::scalar)?,
                abort: self.i64()?,
            }),
        })
    }
}
