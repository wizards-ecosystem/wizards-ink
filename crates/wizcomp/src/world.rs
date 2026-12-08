use std::collections::BTreeMap;

use wasmtime::component::types::{ComponentFunc, ComponentItem, Type};
use wasmtime::component::{Component, ComponentExportIndex, ResourceType};

use wizir::foreign::Reason;
use wizir::foreign::declaration::{Declaration, Function, Wit};
use wizir::numeric::IntKind;

/// Why an artifact cannot be instantiated for its declaration, before any guest code runs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    ImportDenied(String),
    WorldMismatch(String),
    Unsupported(Reason, String),
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ImportDenied(_) => "component-import-denied",
            Self::WorldMismatch(_) => "component-world-mismatch",
            Self::Unsupported(..) => "unsupported-boundary",
        }
    }

    pub fn message(&self, declaration: &Declaration) -> String {
        let name = &declaration.name;
        match self {
            Self::ImportDenied(import) => format!(
                "component `{name}` imports `{import}`, which its declaration does not list: a component is given the callables handed to `instantiate` and nothing else"
            ),
            Self::WorldMismatch(detail) => format!(
                "the artifact of component `{name}` is not world `{}`: {detail}",
                declaration.world
            ),
            Self::Unsupported(reason, detail) => format!(
                "component `{name}` has a shape the boundary cannot reach (reason `{}`): {detail}",
                reason.name()
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Slot {
    Function(usize),
    Method(usize, usize),
}

/// The artifact's exports, each found at its declared place.
#[derive(Debug)]
pub struct Resolved {
    pub exports: BTreeMap<Slot, ComponentExportIndex>,
}

type Found = (Option<String>, String, ComponentItem);

pub fn resolve(
    declaration: &Declaration,
    component: &Component,
    engine: &wasmtime::Engine,
) -> Result<Resolved, Refusal> {
    let kind = component.component_type();
    for (name, extern_) in kind.imports(engine) {
        let Some(import) = declaration
            .imports
            .iter()
            .find(|import| kebab(&import.name) == name)
        else {
            return Err(Refusal::ImportDenied(name.to_string()));
        };
        let ComponentItem::ComponentFunc(func) = &extern_.ty else {
            return Err(Refusal::Unsupported(
                Reason::ImportKind,
                format!("`{name}` is not a function"),
            ));
        };
        check_function(import, func, &BTreeMap::new(), &format!("import `{name}`"))?;
    }
    for import in &declaration.imports {
        if kind.get_import(engine, &kebab(&import.name)).is_none() {
            return Err(Refusal::WorldMismatch(format!(
                "it does not import `{}`, which the declaration lists",
                kebab(&import.name)
            )));
        }
    }
    let (functions, resources) = exported(declaration, &kind, engine)?;
    let declared: BTreeMap<String, ResourceType> = declaration
        .resources
        .iter()
        .map(|resource| {
            resources
                .get(&kebab(&resource.name))
                .map(|ty| (resource.name.clone(), *ty))
                .ok_or_else(|| {
                    Refusal::WorldMismatch(format!(
                        "it exports no resource `{}`",
                        kebab(&resource.name)
                    ))
                })
        })
        .collect::<Result<_, _>>()?;
    let mut exports = BTreeMap::new();
    for (parent, name, item) in functions {
        let ComponentItem::ComponentFunc(func) = item else {
            continue;
        };
        let (slot, wanted) = locate(declaration, &name).ok_or_else(|| {
            Refusal::WorldMismatch(format!(
                "it exports `{name}`, which the declaration does not list"
            ))
        })?;
        check_function(wanted, &func, &declared, &format!("export `{name}`"))?;
        let parent_index = match &parent {
            Some(parent) => component.get_export_index(None, parent),
            None => None,
        };
        let index = component
            .get_export_index(parent_index.as_ref(), &name)
            .ok_or_else(|| Refusal::WorldMismatch(format!("`{name}` has no export index")))?;
        if exports.insert(slot, index).is_some() {
            return Err(Refusal::WorldMismatch(format!(
                "it exports `{name}` more than once"
            )));
        }
    }
    let wanted = declaration.functions.len()
        + declaration
            .resources
            .iter()
            .map(|resource| resource.methods.len())
            .sum::<usize>();
    if exports.len() != wanted {
        return Err(Refusal::WorldMismatch(
            "it does not export every function and method the declaration lists".to_string(),
        ));
    }
    Ok(Resolved { exports })
}

fn exported(
    declaration: &Declaration,
    kind: &wasmtime::component::types::Component,
    engine: &wasmtime::Engine,
) -> Result<(Vec<Found>, BTreeMap<String, ResourceType>), Refusal> {
    let package = declaration
        .world
        .split_once('/')
        .map_or("", |(package, _)| package);
    let mut functions = Vec::new();
    let mut resources = BTreeMap::new();
    for (name, extern_) in kind.exports(engine) {
        match &extern_.ty {
            ComponentItem::ComponentFunc(_) => {
                functions.push((None, name.to_string(), extern_.ty.clone()));
            }
            ComponentItem::ComponentInstance(instance) => {
                if !name.starts_with(&format!("{package}/")) {
                    return Err(Refusal::WorldMismatch(format!(
                        "it exports `{name}`, outside package `{package}`"
                    )));
                }
                for (inner, inner_item) in instance.exports(engine) {
                    match inner_item.ty {
                        ComponentItem::Resource(resource) => {
                            resources.insert(inner.to_string(), resource);
                        }
                        ComponentItem::ComponentFunc(_) => {
                            functions.push((
                                Some(name.to_string()),
                                inner.to_string(),
                                inner_item.ty,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            ComponentItem::Type(_) | ComponentItem::Resource(_) => {}
            _ => {
                return Err(Refusal::Unsupported(
                    Reason::Shape,
                    format!("export `{name}` is not a function or an interface"),
                ));
            }
        }
    }
    Ok((functions, resources))
}

fn locate<'declaration>(
    declaration: &'declaration Declaration,
    name: &str,
) -> Option<(Slot, &'declaration Function)> {
    if let Some(rest) = name.strip_prefix("[method]") {
        let (resource, method) = rest.split_once('.')?;
        let (at, owner) = declaration
            .resources
            .iter()
            .enumerate()
            .find(|(_, candidate)| kebab(&candidate.name) == resource)?;
        return owner
            .methods
            .iter()
            .position(|function| kebab(&function.name) == method)
            .map(|index| (Slot::Method(at, index), &owner.methods[index]));
    }
    declaration
        .functions
        .iter()
        .position(|function| kebab(&function.name) == name)
        .map(|index| (Slot::Function(index), &declaration.functions[index]))
}

fn check_function(
    declared: &Function,
    actual: &ComponentFunc,
    resources: &BTreeMap<String, ResourceType>,
    place: &str,
) -> Result<(), Refusal> {
    if actual.async_() {
        return Err(Refusal::Unsupported(
            Reason::AsyncCanonicalAbi,
            format!("{place} uses the asynchronous canonical ABI"),
        ));
    }
    let params: Vec<Type> = actual.params().map(|(_, ty)| ty).collect();
    let results: Vec<Type> = actual.results().collect();
    let matches = params.len() == declared.params.len()
        && params
            .iter()
            .zip(&declared.params)
            .all(|(ty, wit)| agrees(wit, ty, resources))
        && match (&declared.result, results.as_slice()) {
            (Wit::Unit, []) => true,
            (wit, [ty]) => agrees(wit, ty, resources),
            _ => false,
        };
    if matches {
        Ok(())
    } else {
        Err(Refusal::WorldMismatch(format!(
            "{place} does not have the declared signature of `{}`",
            declared.name
        )))
    }
}

fn agrees(wit: &Wit, ty: &Type, resources: &BTreeMap<String, ResourceType>) -> bool {
    match (wit, ty) {
        (Wit::Bool, Type::Bool)
        | (Wit::F32, Type::Float32)
        | (Wit::F64 | Wit::Float, Type::Float64)
        | (Wit::Text, Type::String) => true,
        (Wit::Int(kind), ty) => matches!(
            (kind, ty),
            (IntKind::I8, Type::S8)
                | (IntKind::I16, Type::S16)
                | (IntKind::I32, Type::S32)
                | (IntKind::I64, Type::S64)
                | (IntKind::U8, Type::U8)
                | (IntKind::U16, Type::U16)
                | (IntKind::U32, Type::U32)
                | (IntKind::U64, Type::U64)
        ),
        (Wit::Bytes, Type::List(list)) => list.ty() == Type::U8,
        (Wit::List(item), Type::List(list)) => agrees(item, &list.ty(), resources),
        (Wit::Option(item), Type::Option(option)) => agrees(item, &option.ty(), resources),
        (Wit::Result(ok, err), Type::Result(result)) => {
            optional(ok, result.ok().as_ref(), resources)
                && optional(err, result.err().as_ref(), resources)
        }
        (Wit::Tuple(items), Type::Tuple(tuple)) => {
            let types: Vec<Type> = tuple.types().collect();
            items.len() == types.len()
                && items
                    .iter()
                    .zip(&types)
                    .all(|(wit, ty)| agrees(wit, ty, resources))
        }
        (Wit::Own(name), Type::Own(resource)) | (Wit::Borrow(name), Type::Borrow(resource)) => {
            resources.get(name) == Some(resource)
        }
        _ => false,
    }
}

fn optional(wit: &Wit, ty: Option<&Type>, resources: &BTreeMap<String, ResourceType>) -> bool {
    match (wit, ty) {
        (Wit::Unit, None) => true,
        (wit, Some(ty)) => agrees(wit, ty, resources),
        _ => false,
    }
}

pub(crate) fn kebab(name: &str) -> String {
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
