use crate::ast::{
    ForeignDef, ForeignKind, ForeignMember, MemberKind, Module, Param, TypeId, TypeRefKind,
};
use crate::numeric::IntKind;

/// A declared type in its canonical ABI form.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wit {
    Bool,
    Int(IntKind),
    F32,
    F64,
    Float,
    Text,
    Bytes,
    Unit,
    List(Box<Self>),
    Option(Box<Self>),
    Result(Box<Self>, Box<Self>),
    Tuple(Vec<Self>),
    Own(String),
    Borrow(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Function {
    /// Where the declaration writes it among its members.
    pub member: usize,
    pub name: String,
    pub params: Vec<Wit>,
    pub result: Wit,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resource {
    pub member: usize,
    pub name: String,
    pub methods: Vec<Function>,
}

/// What a `component` item declares, in the form the artifact is checked against.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Declaration {
    pub name: String,
    pub artifact: String,
    pub world: String,
    pub imports: Vec<Function>,
    pub functions: Vec<Function>,
    pub resources: Vec<Resource>,
}

impl Declaration {
    /// `None` for a binding, and for a declaration with a type that has no canonical form, which the checker already refused.
    pub fn read(def: &ForeignDef, module: &Module) -> Option<Self> {
        if def.kind != ForeignKind::Component {
            return None;
        }
        let world = def
            .clauses
            .iter()
            .find(|clause| clause.key.text == "world")
            .and_then(|clause| clause.words.first())?
            .text
            .clone();
        let resources: Vec<&str> = def
            .members
            .iter()
            .filter(|member| member.kind == MemberKind::Resource)
            .map(|member| member.name.text.as_str())
            .collect();
        let mut declaration = Self {
            name: def.name.text.clone(),
            artifact: def.origin.text.clone(),
            world,
            imports: Vec::new(),
            functions: Vec::new(),
            resources: Vec::new(),
        };
        for (at, member) in def.members.iter().enumerate() {
            match member.kind {
                MemberKind::Import => declaration
                    .imports
                    .push(function(at, member, module, &resources)?),
                MemberKind::Fn => declaration
                    .functions
                    .push(function(at, member, module, &resources)?),
                MemberKind::Resource => {
                    let methods = member
                        .methods
                        .iter()
                        .enumerate()
                        .map(|(index, method)| function(index, method, module, &resources))
                        .collect::<Option<_>>()?;
                    declaration.resources.push(Resource {
                        member: at,
                        name: member.name.text.clone(),
                        methods,
                    });
                }
            }
        }
        Some(declaration)
    }
}

fn function(
    at: usize,
    member: &ForeignMember,
    module: &Module,
    resources: &[&str],
) -> Option<Function> {
    let params = member
        .params
        .iter()
        .map(|param| parameter(param, module, resources))
        .collect::<Option<_>>()?;
    let result = match member.return_type {
        Some(ty) => wit(ty, module, resources, true)?,
        None => Wit::Unit,
    };
    Some(Function {
        member: at,
        name: member.name.text.clone(),
        params,
        result,
    })
}

fn parameter(param: &Param, module: &Module, resources: &[&str]) -> Option<Wit> {
    Some(match wit(param.ty, module, resources, true)? {
        Wit::Own(name) if param.read => Wit::Borrow(name),
        other => other,
    })
}

/// A resource crosses only as a whole parameter or result, where the wrapper can carry its handle.
fn wit(ty: TypeId, module: &Module, resources: &[&str], top: bool) -> Option<Wit> {
    let nested = |ty| wit(ty, module, resources, false);
    match &module.ty(ty).kind {
        TypeRefKind::Path { segments, args } => {
            let name = segments.last()?.text.as_str();
            Some(match (name, args.as_slice()) {
                ("Bool", []) => Wit::Bool,
                ("Int" | "Int64", []) => Wit::Int(IntKind::I64),
                ("Int8", []) => Wit::Int(IntKind::I8),
                ("Int16", []) => Wit::Int(IntKind::I16),
                ("Int32", []) => Wit::Int(IntKind::I32),
                ("Uint8", []) => Wit::Int(IntKind::U8),
                ("Uint16", []) => Wit::Int(IntKind::U16),
                ("Uint32", []) => Wit::Int(IntKind::U32),
                ("Uint64", []) => Wit::Int(IntKind::U64),
                ("Float32", []) => Wit::F32,
                ("Float64", []) => Wit::F64,
                ("Float", []) => Wit::Float,
                ("String", []) => Wit::Text,
                ("Bytes", []) => Wit::Bytes,
                ("List", [item]) => Wit::List(Box::new(nested(*item)?)),
                ("Option", [item]) => Wit::Option(Box::new(nested(*item)?)),
                ("Result", [ok, err]) => {
                    Wit::Result(Box::new(nested(*ok)?), Box::new(nested(*err)?))
                }
                (name, []) if top && resources.contains(&name) => Wit::Own(name.to_string()),
                _ => return None,
            })
        }
        TypeRefKind::Tuple(items) if items.is_empty() => Some(Wit::Unit),
        TypeRefKind::Tuple(items) => Some(Wit::Tuple(
            items
                .iter()
                .map(|&item| nested(item))
                .collect::<Option<_>>()?,
        )),
        TypeRefKind::Optional(inner) => Some(Wit::Option(Box::new(nested(*inner)?))),
        TypeRefKind::Fn { .. } | TypeRefKind::Missing => None,
    }
}

pub fn kebab(name: &str) -> String {
    let mut text = String::new();
    for (index, character) in name.chars().enumerate() {
        if character == '_' {
            text.push('-');
        } else if character.is_ascii_uppercase() {
            if index > 0 {
                text.push('-');
            }
            text.push(character.to_ascii_lowercase());
        } else {
            text.push(character);
        }
    }
    text
}
