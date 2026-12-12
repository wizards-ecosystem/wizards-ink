//! The toolchain catalogue's types as the image's: a builtin's signature instantiated at its arguments,
//! and each catalogue declaration's field types ([ADR-0236] item 2).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::code::{Shape, TypeId, Types};
use crate::ids::{EnumId, StructId};
use crate::language::{self, Function, Nominal};
use crate::numeric::{FloatKind, IntKind, NumKind};
use crate::prelude::OPTION;
use crate::run_world::{RunEnum, RunStruct};

/// A type as the catalogue writes it, its type variables by position.
#[derive(Debug)]
enum Written {
    Var(u32),
    /// The call cannot return: no register holds its result, which is Any.
    Never,
    Leaf(Shape),
    List(Box<Self>),
    Map(Box<Self>, Box<Self>),
    Set(Box<Self>),
    Deque(Box<Self>),
    Heap(Box<Self>),
    Task(Box<Self>),
    Chan(Box<Self>),
    Tuple(Vec<Self>),
    Struct(StructId, Vec<Self>),
    Enum(EnumId, Vec<Self>),
}

impl Written {
    /// The type at `args`: a variable past them is Any.
    fn build(&self, types: &mut Types, args: &[TypeId]) -> TypeId {
        let shape = match self {
            Self::Var(index) => {
                return match args.get(*index as usize) {
                    Some(&arg) => arg,
                    None => types.any(),
                };
            }
            Self::Never => Shape::Any,
            Self::Leaf(shape) => shape.clone(),
            Self::List(element) => Shape::List(element.build(types, args)),
            Self::Map(key, value) => {
                let key = key.build(types, args);
                Shape::Map(key, value.build(types, args))
            }
            Self::Set(element) => Shape::Set(element.build(types, args)),
            Self::Deque(element) => Shape::Deque(element.build(types, args)),
            Self::Heap(element) => Shape::Heap(element.build(types, args)),
            Self::Task(element) => Shape::Task(element.build(types, args)),
            Self::Chan(element) => Shape::Chan(element.build(types, args)),
            Self::Tuple(parts) => Shape::Tuple(build_all(parts, types, args)),
            Self::Struct(id, parts) => Shape::Struct(*id, build_all(parts, types, args)),
            Self::Enum(id, parts) => Shape::Enum(*id, build_all(parts, types, args)),
        };
        types.intern(shape)
    }

    /// Binds each variable not yet bound to the part of `actual` it stands for.
    fn bind(&self, types: &Types, actual: TypeId, bound: &mut [Option<TypeId>]) {
        let Some(shape) = types.get(actual) else {
            return;
        };
        let parts: Vec<(&Self, TypeId)> = match (self, shape) {
            (Self::Var(index), _) => {
                if let Some(slot @ None) = bound.get_mut(*index as usize) {
                    *slot = Some(actual);
                }
                return;
            }
            (Self::List(element), Shape::List(part))
            | (Self::Set(element), Shape::Set(part))
            | (Self::Deque(element), Shape::Deque(part))
            | (Self::Heap(element), Shape::Heap(part))
            | (Self::Task(element), Shape::Task(part))
            | (Self::Chan(element), Shape::Chan(part)) => vec![(element, *part)],
            (Self::Map(key, value), Shape::Map(k, v)) => vec![(key, *k), (value, *v)],
            (Self::Tuple(written), Shape::Tuple(parts)) => {
                written.iter().zip(parts.iter().copied()).collect()
            }
            (Self::Struct(id, written), Shape::Struct(declared, parts)) if id == declared => {
                written.iter().zip(parts.iter().copied()).collect()
            }
            (Self::Enum(id, written), Shape::Enum(declared, parts)) if id == declared => {
                written.iter().zip(parts.iter().copied()).collect()
            }
            _ => return,
        };
        for (written, part) in parts {
            written.bind(types, part, bound);
        }
    }
}

fn build_all(parts: &[Written], types: &mut Types, args: &[TypeId]) -> Vec<TypeId> {
    parts.iter().map(|part| part.build(types, args)).collect()
}

/// A builtin's declared signature.
#[derive(Debug)]
struct Signature {
    vars: usize,
    params: Vec<Written>,
    result: Written,
}

fn signatures() -> &'static [Signature] {
    static SIGNATURES: OnceLock<Vec<Signature>> = OnceLock::new();
    SIGNATURES.get_or_init(|| {
        language::functions()
            .iter()
            .map(|row| {
                let vars: Vec<&str> = row
                    .generics
                    .iter()
                    .map(|generic| {
                        let bound = generic.strip_prefix("resource ").unwrap_or(generic);
                        bound.split_once(':').map_or(bound, |(name, _)| name).trim()
                    })
                    .collect();
                let read = |written: &str| parse(row, written, &vars, row.module);
                Signature {
                    vars: vars.len(),
                    params: row.params.iter().map(|param| read(param)).collect(),
                    result: read(&row.result),
                }
            })
            .collect()
    })
}

/// A builtin's parameters and result at the arguments a call passes: each type variable is what the
/// argument at its first occurrence, in parameter order, holds there, or Any.
pub(crate) fn instantiate(
    types: &mut Types,
    builtin: usize,
    arguments: &[Option<TypeId>],
) -> Option<(Vec<TypeId>, TypeId)> {
    let signature = signatures().get(builtin)?;
    let mut bound = vec![None; signature.vars];
    for (param, argument) in signature.params.iter().zip(arguments) {
        if let Some(argument) = argument {
            param.bind(types, *argument, &mut bound);
        }
    }
    let any = types.any();
    let args: Vec<TypeId> = bound.into_iter().map(|arg| arg.unwrap_or(any)).collect();
    let params = build_all(&signature.params, types, &args);
    Some((params, signature.result.build(types, &args)))
}

/// A catalogue declaration's type parameters and its field types, or each variant's payload types,
/// over `Param`s.
#[derive(Debug)]
struct Declared {
    generics: u32,
    /// A struct's field names.
    names: Vec<&'static str>,
    fields: Vec<Vec<Written>>,
}

/// Each catalogue type row's declaration, in row order.
fn declarations() -> &'static [Declared] {
    static DECLARATIONS: OnceLock<Vec<Declared>> = OnceLock::new();
    DECLARATIONS.get_or_init(|| language::types().iter().map(declared).collect())
}

fn declared(row: &'static language::Type) -> Declared {
    let refuse = |what: &str| -> ! {
        language::defect(row.line, format_args!("`{}`: {what}", row.declaration))
    };
    let (head, body) = row
        .declaration
        .split_once('{')
        .unwrap_or_else(|| refuse("a type declaration has a body"));
    let vars: Vec<&str> = head
        .split_once('<')
        .map(|(_, generics)| {
            generics
                .trim_end()
                .trim_end_matches('>')
                .split(',')
                .map(str::trim)
                .collect()
        })
        .unwrap_or_default();
    let body = body
        .trim_end()
        .strip_suffix('}')
        .unwrap_or_else(|| refuse("a declaration's body ends it"));
    let read = |written: &str| parse_in(row.line, written, &vars, row.module);
    let mut names = Vec::new();
    let fields = match row.nominal() {
        Nominal::Struct(_) => vec![
            split(body)
                .into_iter()
                .map(|field| {
                    let (name, ty) = field
                        .split_once(':')
                        .unwrap_or_else(|| refuse("a field has a type"));
                    names.push(name.trim());
                    read(ty.trim())
                })
                .collect(),
        ],
        Nominal::Enum(..) => split(body)
            .into_iter()
            .map(|variant| match variant.split_once('(') {
                Some((_, payload)) => split(
                    payload
                        .strip_suffix(')')
                        .unwrap_or_else(|| refuse("a variant's payload closes")),
                )
                .into_iter()
                .map(|ty| read(ty))
                .collect(),
                None => Vec::new(),
            })
            .collect(),
    };
    Declared {
        generics: vars.len() as u32,
        names,
        fields,
    }
}

/// The catalogue's declarations as a program's world begins with them.
pub(crate) fn world(types: &mut Types) -> (Vec<RunStruct>, Vec<RunEnum>) {
    let (mut structs, mut enums) = (Vec::new(), Vec::new());
    let (struct_templates, enum_templates) = templates(types);
    let (mut struct_templates, mut enum_templates) =
        (struct_templates.into_iter(), enum_templates.into_iter());
    for (row, declared) in language::types().iter().zip(declarations()) {
        match row.nominal() {
            Nominal::Struct(name) => {
                let (generics, field_types) = struct_templates.next().unwrap_or_default();
                structs.push(RunStruct {
                    name: name.to_string(),
                    generics,
                    fields: declared
                        .names
                        .iter()
                        .map(|name| (*name).to_string())
                        .collect(),
                    field_types,
                    close: None,
                });
            }
            Nominal::Enum(name, variants) => {
                let (generics, payloads) = enum_templates.next().unwrap_or_default();
                enums.push(RunEnum {
                    name: name.to_string(),
                    generics,
                    variants: variants.into_iter().map(str::to_string).collect(),
                    payloads,
                    labels: Vec::new(),
                });
            }
        }
    }
    (structs, enums)
}

/// Each catalogue declaration's type parameters and field types (a struct's as its one variant), in
/// the order of the image's struct and enum tables.
pub(crate) fn templates(
    types: &mut Types,
) -> (Vec<(u32, Vec<TypeId>)>, Vec<(u32, Vec<Vec<TypeId>>)>) {
    let (mut structs, mut enums) = (Vec::new(), Vec::new());
    for (row, declared) in language::types().iter().zip(declarations()) {
        let params: Vec<TypeId> = (0..declared.generics)
            .map(|index| types.intern(Shape::Param(index)))
            .collect();
        let fields: Vec<Vec<TypeId>> = declared
            .fields
            .iter()
            .map(|variant| build_all(variant, types, &params))
            .collect();
        match row.nominal() {
            Nominal::Struct(_) => structs.push((
                declared.generics,
                fields.into_iter().next().unwrap_or_default(),
            )),
            Nominal::Enum(..) => enums.push((declared.generics, fields)),
        }
    }
    (structs, enums)
}

/// The parts of a comma-separated list at its top level.
fn split(text: &str) -> Vec<&str> {
    let (mut depth, mut start, mut parts) = (0_i32, 0, Vec::new());
    for (at, character) in text.char_indices().chain([(text.len(), ',')]) {
        match character {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                let part = text[start..at].trim();
                if !part.is_empty() {
                    parts.push(part);
                }
                start = at + 1;
            }
            _ => {}
        }
    }
    parts
}

fn parse(row: &Function, written: &str, vars: &[&str], module: Option<&str>) -> Written {
    parse_in(row.line, written, vars, module)
}

fn parse_in(line: u32, written: &str, vars: &[&str], module: Option<&str>) -> Written {
    let ty = written
        .strip_prefix("inout ")
        .or_else(|| written.strip_prefix("read "))
        .unwrap_or(written)
        .trim();
    let read = |part: &str| parse_in(line, part, vars, module);
    if let Some(inner) = ty.strip_suffix('?') {
        return Written::Enum(OPTION, vec![read(inner)]);
    }
    if let Some(index) = vars.iter().position(|var| *var == ty) {
        return Written::Var(index as u32);
    }
    if let Some(parts) = ty.strip_prefix('(').and_then(|ty| ty.strip_suffix(')')) {
        let parts = split(parts);
        return if parts.is_empty() {
            Written::Leaf(Shape::Unit)
        } else {
            Written::Tuple(parts.into_iter().map(read).collect())
        };
    }
    let (head, args) = match ty.split_once('<') {
        Some((head, args)) => (head, split(args.strip_suffix('>').unwrap_or(args))),
        None => (ty, Vec::new()),
    };
    let mut args = args.into_iter().map(read);
    let mut next = || {
        args.next().unwrap_or_else(|| {
            language::defect(line, format_args!("`{ty}` names its type arguments"))
        })
    };
    let one = |next: &mut dyn FnMut() -> Written| Box::new(next());
    match head {
        "Never" => Written::Never,
        "Float" => Written::Leaf(Shape::Float),
        "Bool" => Written::Leaf(Shape::Bool),
        "String" => Written::Leaf(Shape::Str),
        "Bytes" => Written::Leaf(Shape::Bytes),
        "List" => Written::List(one(&mut next)),
        "Map" => {
            let key = one(&mut next);
            Written::Map(key, one(&mut next))
        }
        "Set" => Written::Set(one(&mut next)),
        "Deque" => Written::Deque(one(&mut next)),
        "Heap" => Written::Heap(one(&mut next)),
        "Task" => Written::Task(one(&mut next)),
        "Channel" => Written::Chan(one(&mut next)),
        _ => {
            if let Some(shape) = scalar(head) {
                return Written::Leaf(shape);
            }
            let parts: Vec<Written> = std::iter::from_fn(|| Some(next()))
                .take(arity(head, module))
                .collect();
            match nominal(head, module) {
                Some(NominalId::Struct(id)) => Written::Struct(id, parts),
                Some(NominalId::Enum(id)) => Written::Enum(id, parts),
                None => language::defect(line, format_args!("unrecognized signature type `{ty}`")),
            }
        }
    }
}

fn scalar(name: &str) -> Option<Shape> {
    let row = language::scalars()
        .iter()
        .find(|row| row.name == name || row.spellings.iter().any(|spelling| spelling == name))?;
    IntKind::named(&row.name)
        .map(NumKind::Int)
        .or_else(|| FloatKind::named(&row.name).map(NumKind::Raw))
        .map(Shape::of_number)
}

#[derive(Clone, Copy)]
enum NominalId {
    Struct(StructId),
    Enum(EnumId),
}

/// Each catalogue type by its module and name: its id and how many type parameters it takes.
fn nominals() -> &'static HashMap<(Option<&'static str>, &'static str), (NominalId, usize)> {
    static NOMINALS: OnceLock<HashMap<(Option<&'static str>, &'static str), (NominalId, usize)>> =
        OnceLock::new();
    NOMINALS.get_or_init(|| {
        let (mut structs, mut enums) = (0, 0);
        language::types()
            .iter()
            .map(|row| {
                let generics = row
                    .declaration
                    .split_once('{')
                    .and_then(|(head, _)| head.split_once('<'))
                    .map_or(0, |(_, generics)| generics.split(',').count());
                let (name, id) = match row.nominal() {
                    Nominal::Struct(name) => {
                        structs += 1;
                        (name, NominalId::Struct(StructId(structs - 1)))
                    }
                    Nominal::Enum(name, _) => {
                        enums += 1;
                        (name, NominalId::Enum(EnumId(enums - 1)))
                    }
                };
                ((row.module, name), (id, generics))
            })
            .collect()
    })
}

fn lookup(head: &str, module: Option<&str>) -> Option<(NominalId, usize)> {
    let nominals = nominals();
    match head.split_once('.') {
        Some((module, name)) => nominals.get(&(Some(module), name)),
        None => nominals
            .get(&(module, head))
            .or_else(|| nominals.get(&(None, head))),
    }
    .copied()
}

fn nominal(head: &str, module: Option<&str>) -> Option<NominalId> {
    lookup(head, module).map(|(id, _)| id)
}

fn arity(head: &str, module: Option<&str>) -> usize {
    lookup(head, module).map_or(0, |(_, generics)| generics)
}
