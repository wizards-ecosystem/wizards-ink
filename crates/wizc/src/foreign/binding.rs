use crate::ast::{
    ClauseWord, ForeignDef, ForeignKind, MemberKind, Module, Param, TypeId, TypeRefKind,
};
use crate::foreign::contract::{param_name, validate};
use crate::foreign::evidence::{EvidenceClass, binding_class};
use crate::numeric::IntKind;

/// A `resource Name cleanup "symbol"` header clause, optionally ending `transfer yes`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ResourceClause<'def> {
    pub name: &'def str,
    pub cleanup: &'def str,
    pub transfer: bool,
}

impl ForeignDef {
    /// The first word of the header clause `key`.
    pub fn header(&self, key: &str) -> Option<&str> {
        self.clauses
            .iter()
            .find(|clause| clause.key.text == key)
            .and_then(|clause| clause.words.first())
            .map(|word| word.text.as_str())
    }

    /// The binding's resources in clause order; the nth is the member `members.len() + n` of a wrapper call.
    pub fn resources(&self) -> impl Iterator<Item = ResourceClause<'_>> {
        self.clauses
            .iter()
            .filter(|clause| clause.key.text == "resource")
            .map(|clause| {
                let words = clause.words.as_slice();
                ResourceClause {
                    name: word(words, 0),
                    cleanup: word(words, 2),
                    transfer: words.len() == 5
                        && word(words, 3) == "transfer"
                        && word(words, 4) == "yes",
                }
            })
    }
}

fn word(words: &[ClauseWord], at: usize) -> &str {
    words.get(at).map_or("", |word| word.text.as_str())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Affinity {
    Any,
    Loader,
}

/// A number or flag in the table's classes: an integer of a declared width, or a float.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scalar {
    Bool,
    Int(IntKind),
    Float,
    F32,
    F64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Callback {
    pub params: Vec<Scalar>,
    pub result: Option<Scalar>,
    pub abort: i64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Cross {
    Scalar(Scalar),
    View { writable: bool },
    Text,
    Handle,
    Callback(Callback),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Returns {
    Value(Option<Scalar>),
    Status,
    SizeOrError,
    Handle,
    NullableHandle,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Function {
    pub name: String,
    pub symbol: String,
    pub params: Vec<Cross>,
    pub returns: Returns,
    /// The symbol of the function's own `cleanup` clause, which launch resolves.
    pub cleanup: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resource {
    pub name: String,
    pub cleanup: String,
    pub transfer: bool,
}

/// What a `binding` item declares, in the form the runtime calls through.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Binding {
    pub name: String,
    pub library: String,
    pub class: EvidenceClass,
    pub affinity: Affinity,
    pub twin: Option<String>,
    pub resources: Vec<Resource>,
    /// One for each member of the item, in order.
    pub functions: Vec<Function>,
}

impl Binding {
    /// `None` for a component and for a binding the checker refused, which no wrapper is made for.
    pub fn read(def: &ForeignDef, module: &Module) -> Option<Self> {
        if def.kind != ForeignKind::Binding
            || !validate(def, module).is_empty()
            || def
                .members
                .iter()
                .any(|member| member.kind != MemberKind::Fn)
        {
            return None;
        }
        let resources: Vec<Resource> = def
            .resources()
            .map(|clause| Resource {
                name: clause.name.to_string(),
                cleanup: clause.cleanup.to_string(),
                transfer: clause.transfer,
            })
            .collect();
        let names: Vec<&str> = resources.iter().map(|r| r.name.as_str()).collect();
        let functions = def
            .members
            .iter()
            .map(|member| function(member, module, &names))
            .collect::<Option<_>>()?;
        Some(Self {
            name: def.name.text.clone(),
            library: def.origin.text.clone(),
            class: binding_class(def),
            affinity: match def.header("affinity")? {
                "loader" => Affinity::Loader,
                _ => Affinity::Any,
            },
            twin: Some(def.header("twin")?)
                .filter(|twin| *twin != "none")
                .map(str::to_string),
            resources,
            functions,
        })
    }
}

fn function(
    member: &crate::ast::ForeignMember,
    module: &Module,
    resources: &[&str],
) -> Option<Function> {
    let clause = |key: &str| member.clauses.iter().find(|clause| clause.key.text == key);
    let symbol = clause("symbol")?.words.first()?.text.clone();
    let callback = clause("callbacks").and_then(|clause| match clause.words.as_slice() {
        [name, _, _, _, abort] if name.text != "none" => {
            Some((name.text.as_str(), abort.text.parse::<i64>().ok()?))
        }
        _ => None,
    });
    let params = member
        .params
        .iter()
        .map(|param| {
            let named = param_name(module, param).map(|name| name.text.as_str());
            match callback {
                Some((callback, abort)) if named == Some(callback) => {
                    callback_of(module, param.ty, abort).map(Cross::Callback)
                }
                _ => cross(param, module, resources),
            }
        })
        .collect::<Option<_>>()?;
    let returns = match clause("returns")?.words.first()?.text.as_str() {
        "status" => Returns::Status,
        "size-or-error" => Returns::SizeOrError,
        "handle" => Returns::Handle,
        "nullable-handle" => Returns::NullableHandle,
        _ => Returns::Value(match member.return_type {
            Some(ty) => Some(scalar(module, ty)?),
            None => None,
        }),
    };
    let cleanup = clause("cleanup")
        .and_then(|clause| clause.words.first())
        .filter(|word| word.string)
        .map(|word| word.text.clone());
    Some(Function {
        name: member.name.text.clone(),
        symbol,
        params,
        returns,
        cleanup,
    })
}

fn cross(param: &Param, module: &Module, resources: &[&str]) -> Option<Cross> {
    if let Some(scalar) = scalar(module, param.ty) {
        return Some(Cross::Scalar(scalar));
    }
    let TypeRefKind::Path { segments, args } = &module.ty(param.ty).kind else {
        return None;
    };
    let name = segments.last()?.text.as_str();
    match (name, args.as_slice()) {
        ("Bytes", []) => Some(Cross::View {
            writable: param.inout,
        }),
        ("String", []) => Some(Cross::Text),
        (name, []) if resources.contains(&name) => Some(Cross::Handle),
        _ => None,
    }
}

fn callback_of(module: &Module, ty: TypeId, abort: i64) -> Option<Callback> {
    let TypeRefKind::Fn {
        params,
        return_type,
        ..
    } = &module.ty(ty).kind
    else {
        return None;
    };
    Some(Callback {
        params: params
            .iter()
            .map(|&param| scalar(module, param))
            .collect::<Option<_>>()?,
        result: match return_type {
            Some(ty) if !matches!(&module.ty(*ty).kind, TypeRefKind::Tuple(items) if items.is_empty()) => {
                Some(scalar(module, *ty)?)
            }
            _ => None,
        },
        abort,
    })
}

pub fn scalar(module: &Module, ty: TypeId) -> Option<Scalar> {
    let TypeRefKind::Path { segments, args } = &module.ty(ty).kind else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    Some(match segments.last()?.text.as_str() {
        "Bool" => Scalar::Bool,
        "Int" | "Int64" => Scalar::Int(IntKind::I64),
        "Int8" => Scalar::Int(IntKind::I8),
        "Int16" => Scalar::Int(IntKind::I16),
        "Int32" => Scalar::Int(IntKind::I32),
        "Uint8" => Scalar::Int(IntKind::U8),
        "Uint16" => Scalar::Int(IntKind::U16),
        "Uint32" => Scalar::Int(IntKind::U32),
        "Uint64" => Scalar::Int(IntKind::U64),
        "Float" => Scalar::Float,
        "Float32" => Scalar::F32,
        "Float64" => Scalar::F64,
        _ => return None,
    })
}
