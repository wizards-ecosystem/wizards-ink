//! The toolchain catalogue's types as the image's: each builtin's signature and each catalogue
//! declaration's field types, as templates over `Param`s ([ADR-0236] item 2).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::code::{Shape, TypeId, Types};
use crate::ids::{BuiltinId, EnumId, StructId};
use crate::language::{self, Nominal};
use crate::numeric::{FloatKind, IntKind, NumKind};
use crate::prelude::OPTION;
use crate::run_world::{RunDomains, RunEnum, RunStruct};

/// A builtin's declared signature: how many type variables, and its parameters and result over them.
#[derive(Clone, Debug)]
pub struct Signature {
    pub generics: u32,
    /// The trait each bounded type variable has.
    pub bounds: Vec<(u32, &'static str)>,
    pub params: Vec<TypeId>,
    pub result: TypeId,
}

/// A catalogue declaration's type parameters and its field types, or each variant's payload types.
#[derive(Debug)]
struct Declared {
    generics: u32,
    /// A struct's field names.
    names: Vec<&'static str>,
    fields: Vec<Vec<TypeId>>,
}

/// The catalogue's signatures and declarations, interned once in a table of their own.
struct Catalogue {
    types: Types,
    signatures: Vec<Signature>,
    declarations: Vec<Declared>,
}

fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let mut types = Types::default();
        let signatures = language::functions()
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
                let mut read =
                    |written: &str| parse(&mut types, row.line, written, &vars, row.module);
                let params = row.params.iter().map(|param| read(param)).collect();
                let bounds = (0..)
                    .zip(&row.generics)
                    .filter_map(|(index, generic)| Some((index, generic.split_once(':')?.1.trim())))
                    .collect();
                Signature {
                    generics: vars.len() as u32,
                    bounds,
                    params,
                    result: read(&row.result),
                }
            })
            .collect();
        let declarations = language::types()
            .iter()
            .map(|row| declared(&mut types, row))
            .collect();
        Catalogue {
            types,
            signatures,
            declarations,
        }
    })
}

/// The structs a builtin result can contain, through its type arguments, fields and payloads.
pub(crate) fn result_structs(builtin: BuiltinId) -> &'static [StructId] {
    static RESULTS: OnceLock<Vec<Vec<StructId>>> = OnceLock::new();
    let results = RESULTS.get_or_init(|| {
        let catalogue = catalogue();
        let (mut structs, mut enums) = (Vec::new(), Vec::new());
        for (row, declaration) in language::types().iter().zip(&catalogue.declarations) {
            match row.nominal() {
                Nominal::Struct(_) => structs.push(declaration),
                Nominal::Enum(..) => enums.push(declaration),
            }
        }
        catalogue
            .signatures
            .iter()
            .map(|signature| {
                let mut seen = std::collections::BTreeSet::new();
                let mut pending = vec![signature.result];
                let mut made = Vec::new();
                while let Some(id) = pending.pop() {
                    if !seen.insert(id) {
                        continue;
                    }
                    let shape = catalogue.types.shape(id);
                    pending.extend(shape.components());
                    let declaration = match shape {
                        Shape::Struct(id, _) => {
                            made.push(*id);
                            structs[id.0 as usize]
                        }
                        Shape::Enum(id, _) => enums[id.0 as usize],
                        _ => continue,
                    };
                    pending.extend(declaration.fields.iter().flatten().copied());
                }
                made
            })
            .collect()
    });
    &results[builtin.0 as usize]
}

/// A builtin's signature as templates in `types`.
pub fn signature(types: &mut Types, builtin: usize) -> Option<Signature> {
    let catalogue = catalogue();
    let declared = catalogue.signatures.get(builtin)?;
    let mut copied = HashMap::new();
    Some(Signature {
        generics: declared.generics,
        bounds: declared.bounds.clone(),
        params: declared
            .params
            .iter()
            .map(|&param| import(types, &catalogue.types, param, &mut copied))
            .collect(),
        result: import(types, &catalogue.types, declared.result, &mut copied),
    })
}

/// The catalogue's declarations as a program's world begins with them, their field types over
/// `Param`s in `types`.
pub fn world(types: &mut Types) -> (Vec<RunStruct>, Vec<RunEnum>) {
    let catalogue = catalogue();
    let mut copied = HashMap::new();
    let (mut structs, mut enums) = (Vec::new(), Vec::new());
    for (row, declared) in language::types().iter().zip(&catalogue.declarations) {
        let mut fields: Vec<Vec<TypeId>> = declared
            .fields
            .iter()
            .map(|variant| {
                variant
                    .iter()
                    .map(|&ty| import(types, &catalogue.types, ty, &mut copied))
                    .collect()
            })
            .collect();
        match row.nominal() {
            Nominal::Struct(name) => structs.push(RunStruct {
                name: name.to_string(),
                generics: declared.generics,
                fields: declared
                    .names
                    .iter()
                    .map(|name| (*name).to_string())
                    .collect(),
                field_types: fields.pop().unwrap_or_default(),
                close: None,
            }),
            Nominal::Enum(name, variants) => enums.push(RunEnum {
                name: name.to_string(),
                generics: declared.generics,
                variants: variants.into_iter().map(str::to_string).collect(),
                payloads: fields,
                labels: Vec::new(),
            }),
        }
    }
    (structs, enums)
}

/// Whether the prelude's `Arena` and `Graph`, which show as domains, have the shapes showing reads.
pub fn holds_domains(types: &mut Types, structs: &[RunStruct], domains: RunDomains) -> bool {
    let of = |id: StructId, names: &[&str], generics: u32, fields: &[TypeId]| {
        structs.get(id.0 as usize).is_some_and(|info| {
            info.generics == generics && info.fields == names && info.field_types == fields
        })
    };
    let int = types.intern(Shape::Int);
    let ints = types.intern(Shape::List(int));
    let lists = types.intern(Shape::List(ints));
    let tag = types.intern(Shape::Fixed(IntKind::U32));
    let [first, second] = [0, 1].map(|index| types.intern(Shape::Param(index)));
    let slot = types.intern(Shape::Enum(OPTION, vec![first]));
    let values = types.intern(Shape::List(slot));
    let [nodes, links] =
        [first, second].map(|value| types.intern(Shape::Struct(domains.arena, vec![value])));
    of(
        domains.arena,
        &["tag", "marks", "values", "vacant", "live"],
        1,
        &[tag, ints, values, ints, int],
    ) && of(
        domains.graph,
        &["nodes", "links", "ends", "outgoing", "incoming"],
        2,
        &[nodes, links, ints, lists, lists],
    )
}

/// The catalogue's entry `id` as an entry of `types`.
fn import(
    types: &mut Types,
    from: &Types,
    id: TypeId,
    copied: &mut HashMap<TypeId, TypeId>,
) -> TypeId {
    if let Some(&known) = copied.get(&id) {
        return known;
    }
    let shape = from.shape(id);
    let parts: Vec<TypeId> = shape
        .components()
        .map(|part| import(types, from, part, copied))
        .collect();
    let imported = types.intern(shape.rebuilt(&parts));
    copied.insert(id, imported);
    imported
}

fn declared(types: &mut Types, row: &'static language::Type) -> Declared {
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
    let mut read = |written: &str| parse(types, row.line, written, &vars, row.module);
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
                .map(&mut read)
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

/// A written type, its type variables `Param`s by position.
fn parse(
    types: &mut Types,
    line: u32,
    written: &str,
    vars: &[&str],
    module: Option<&str>,
) -> TypeId {
    let ty = written
        .strip_prefix("inout ")
        .or_else(|| written.strip_prefix("read "))
        .unwrap_or(written)
        .trim();
    let read = |types: &mut Types, part: &str| parse(types, line, part, vars, module);
    if let Some(inner) = ty.strip_suffix('?') {
        let inner = read(types, inner);
        return types.intern(Shape::Enum(OPTION, vec![inner]));
    }
    if let Some(index) = vars.iter().position(|var| *var == ty) {
        return types.intern(Shape::Param(index as u32));
    }
    if let Some(parts) = ty.strip_prefix('(').and_then(|ty| ty.strip_suffix(')')) {
        let parts = split(parts);
        let shape = if parts.is_empty() {
            Shape::Unit
        } else {
            Shape::Tuple(parts.into_iter().map(|part| read(types, part)).collect())
        };
        return types.intern(shape);
    }
    let (head, args) = match ty.split_once('<') {
        Some((head, args)) => (head, split(args.strip_suffix('>').unwrap_or(args))),
        None => (ty, Vec::new()),
    };
    let mut args = args
        .into_iter()
        .map(|arg| read(types, arg))
        .collect::<Vec<_>>()
        .into_iter();
    let mut next = || {
        args.next().unwrap_or_else(|| {
            language::defect(line, format_args!("`{ty}` names its type arguments"))
        })
    };
    let shape = match head {
        "Never" => Shape::Never,
        "Float" => Shape::Float,
        "Bool" => Shape::Bool,
        "String" => Shape::Str,
        "Bytes" => Shape::Bytes,
        "List" => Shape::List(next()),
        "Map" => {
            let key = next();
            Shape::Map(key, next())
        }
        "Set" => Shape::Set(next()),
        "Deque" => Shape::Deque(next()),
        "Heap" => Shape::Heap(next()),
        "Task" => Shape::Task(next()),
        "Channel" => Shape::Chan(next()),
        _ => scalar(head).unwrap_or_else(|| {
            let parts = (0..arity(head, module)).map(|_| next()).collect();
            match nominal(head, module) {
                Some(NominalId::Struct(id)) => Shape::Struct(id, parts),
                Some(NominalId::Enum(id)) => Shape::Enum(id, parts),
                None => language::defect(line, format_args!("unrecognized signature type `{ty}`")),
            }
        }),
    };
    types.intern(shape)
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
struct Nominals {
    by_name: HashMap<(Option<&'static str>, &'static str), (NominalId, usize)>,
    opaque_structs: Vec<bool>,
}

pub(crate) fn opaque(id: StructId) -> bool {
    nominals().opaque_structs.get(id.0 as usize) == Some(&true)
}

fn nominals() -> &'static Nominals {
    static NOMINALS: OnceLock<Nominals> = OnceLock::new();
    NOMINALS.get_or_init(|| {
        let mut opaque_structs = Vec::new();
        let mut enums = 0;
        let by_name = language::types()
            .iter()
            .map(|row| {
                let generics = row
                    .declaration
                    .split_once('{')
                    .and_then(|(head, _)| head.split_once('<'))
                    .map_or(0, |(_, generics)| generics.split(',').count());
                let (nominal, opaque) = row.nominal_with_opacity();
                let (name, id) = match nominal {
                    Nominal::Struct(name) => {
                        let id = StructId(opaque_structs.len() as u32);
                        opaque_structs.push(opaque);
                        (name, NominalId::Struct(id))
                    }
                    Nominal::Enum(name, _) => {
                        enums += 1;
                        (name, NominalId::Enum(EnumId(enums - 1)))
                    }
                };
                ((row.module, name), (id, generics))
            })
            .collect();
        Nominals {
            by_name,
            opaque_structs,
        }
    })
}

fn lookup(head: &str, module: Option<&str>) -> Option<(NominalId, usize)> {
    let nominals = &nominals().by_name;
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
