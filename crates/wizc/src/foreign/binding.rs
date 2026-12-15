use crate::ast::{
    ClauseWord, ForeignDef, ForeignKind, Item, MemberKind, Module, Param, TypeId, TypeRefKind,
};
use crate::check::types::Ty;
use crate::check::world::{BuiltinType, builtin_type};
use crate::foreign::contract::{param_name, validate};
use crate::foreign::evidence::binding_class;
use wizir::foreign::binding::{
    Affinity, Binding, Callback, Cross, Function, Resource, Returns, Scalar,
};
use wizir::numeric::{FloatKind, IntKind};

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

/// The path the wrappers call to make the `error` enum from a native code.
pub fn from_code(module: &Module, def: &ForeignDef) -> Vec<String> {
    let error = def.header("error").unwrap_or_default();
    let Some(imported) = module.written_items().iter().find_map(|item| match item {
        Item::Import(import) if import.bound_name().is_some_and(|name| name.text == error) => {
            Some(import)
        }
        _ => None,
    }) else {
        return vec!["from_code".to_string()];
    };
    if imported.path.len() < 2 {
        return vec!["from_code".to_string()];
    }
    let qualifier = module.written_items().iter().find_map(|item| match item {
        Item::Import(import)
            if import.path.len() + 1 == imported.path.len()
                && import
                    .path
                    .iter()
                    .zip(&imported.path)
                    .all(|(module, ty)| module.text == ty.text) =>
        {
            import.bound_name().map(|name| name.text.clone())
        }
        _ => None,
    });
    vec![
        qualifier.unwrap_or_else(|| imported.path[imported.path.len() - 2].text.clone()),
        "from_code".to_string(),
    ]
}

fn word(words: &[ClauseWord], at: usize) -> &str {
    words.get(at).map_or("", |word| word.text.as_str())
}

/// `None` for a component and for a binding the checker refused, which no wrapper is made for.
pub fn read(def: &ForeignDef, module: &Module) -> Option<Binding> {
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
    Some(Binding {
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
    Some(Function {
        name: member.name.text.clone(),
        symbol,
        params,
        returns,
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
    scalar_named(&segments.last()?.text)
}

/// The scalar a type name crosses a native binding or a component as, by any of its spellings.
pub fn scalar_named(name: &str) -> Option<Scalar> {
    let BuiltinType::Scalar(row, ty) = builtin_type(name)? else {
        return None;
    };
    row.foreign?;
    Some(match ty {
        Ty::Bool => Scalar::Bool,
        Ty::Int => Scalar::Int(IntKind::I64),
        Ty::Fixed(kind) => Scalar::Int(*kind),
        Ty::Float => Scalar::Float,
        Ty::Raw(FloatKind::F32) => Scalar::F32,
        Ty::Raw(FloatKind::F64) => Scalar::F64,
        _ => return None,
    })
}
