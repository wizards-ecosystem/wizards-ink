use std::sync::OnceLock;

use wizir::language::{self, Container, Scalar, defect};
use wizir::numeric::{FloatKind, IntKind};

use crate::check::traits::Trait;
use crate::check::types::Ty;
use crate::check::types::materialize::Materializer;

use super::language::{compiler_owned, container_bounds};

/// The compiler-owned enums, which lead `World::enums`.
pub const PRELUDE_ENUMS: usize = 13;

/// A built-in container, as the checker builds its type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ContainerKind {
    List,
    Map,
    Set,
    Deque,
    Heap,
    Task,
    Channel,
}

impl ContainerKind {
    const ALL: [Self; 7] = [
        Self::List,
        Self::Map,
        Self::Set,
        Self::Deque,
        Self::Heap,
        Self::Task,
        Self::Channel,
    ];

    /// The name of its row: the one place a container row meets the checker's types.
    fn row_name(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Map => "Map",
            Self::Set => "Set",
            Self::Deque => "Deque",
            Self::Heap => "Heap",
            Self::Task => "Task",
            Self::Channel => "Channel",
        }
    }

    /// The type of one argument; `None` for `Map`, which takes two.
    pub(crate) fn unary(self) -> Option<fn(Box<Ty>) -> Ty> {
        match self {
            Self::List => Some(Ty::List),
            Self::Set => Some(Ty::Set),
            Self::Deque => Some(Ty::Deque),
            Self::Heap => Some(Ty::Heap),
            Self::Task => Some(Ty::Task),
            Self::Channel => Some(Ty::Chan),
            Self::Map => None,
        }
    }
}

/// A container row with its kind and the bound each argument must meet, by parameter.
#[derive(Debug)]
pub(crate) struct ContainerType {
    pub(crate) row: &'static Container,
    pub(crate) kind: ContainerKind,
    pub(crate) bounds: Vec<Option<Trait>>,
}

/// What a built-in type's name means: a scalar row and its type, or a container.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BuiltinType {
    Scalar(&'static Scalar, &'static Ty),
    Container(&'static ContainerType),
}

struct BuiltinTypes {
    scalars: Vec<Ty>,
    containers: Vec<ContainerType>,
}

/// The checker's type for a scalar row, by the row's name: the one place a scalar row meets the checker's types.
fn scalar_ty(name: &str) -> Option<Ty> {
    match name {
        "Float" => Some(Ty::Float),
        "Bool" => Some(Ty::Bool),
        "String" => Some(Ty::Str),
        "Bytes" => Some(Ty::Bytes),
        "Never" => Some(Ty::Never),
        _ => IntKind::named(name)
            .map(Ty::integer)
            .or_else(|| FloatKind::named(name).map(Ty::Raw)),
    }
}

/// Each scalar and container row bound to the checker's type; a row with no type, or a type with no
/// row, stops the toolchain.
fn builtin_types() -> &'static BuiltinTypes {
    static TYPES: OnceLock<BuiltinTypes> = OnceLock::new();
    TYPES.get_or_init(|| {
        let scalars: Vec<Ty> = language::scalars()
            .iter()
            .map(|row| {
                scalar_ty(&row.name).unwrap_or_else(|| {
                    defect(row.line, format_args!("`{}` is no scalar type", row.name))
                })
            })
            .collect();
        let every = [Ty::Float, Ty::Bool, Ty::Str, Ty::Bytes, Ty::Never]
            .into_iter()
            .chain(IntKind::ALL.map(Ty::integer))
            .chain(FloatKind::ALL.map(Ty::Raw));
        for ty in every {
            if !scalars.contains(&ty) {
                defect(1, format_args!("no `[[scalar]]` row is `{ty:?}`"));
            }
        }
        let containers: Vec<ContainerType> = language::containers()
            .iter()
            .map(|row| {
                let kind = ContainerKind::ALL
                    .into_iter()
                    .find(|kind| kind.row_name() == row.name)
                    .unwrap_or_else(|| {
                        defect(
                            row.line,
                            format_args!("`{}` is no container type", row.name),
                        )
                    });
                let bounds = container_bounds(row);
                let arity = if kind.unary().is_some() { 1 } else { 2 };
                if bounds.len() != arity {
                    defect(
                        row.line,
                        format_args!("`{}` takes {arity} parameters", row.name),
                    );
                }
                ContainerType { row, kind, bounds }
            })
            .collect();
        for kind in ContainerKind::ALL {
            if !containers.iter().any(|container| container.kind == kind) {
                defect(
                    1,
                    format_args!("no `[[container]]` row is `{}`", kind.row_name()),
                );
            }
        }
        BuiltinTypes {
            scalars,
            containers,
        }
    })
}

/// The scalar or container a name means, by its row's name or another spelling.
pub(crate) fn builtin_type(name: &str) -> Option<BuiltinType> {
    let types = builtin_types();
    if let Some(at) = language::scalars()
        .iter()
        .position(|row| row.name == name || row.spellings.iter().any(|spelled| spelled == name))
    {
        return Some(BuiltinType::Scalar(
            &language::scalars()[at],
            &types.scalars[at],
        ));
    }
    types
        .containers
        .iter()
        .find(|container| container.row.name == name)
        .map(BuiltinType::Container)
}

/// Every name no program type takes: each scalar's names, each container's, and each type every module
/// names bare, in that order.
pub fn reserved_type_names() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<&'static str> = Vec::new();
        let written = language::scalars()
            .iter()
            .flat_map(|row| [&row.name].into_iter().chain(&row.spellings))
            .map(|name| &**name)
            .chain(language::containers().iter().map(|row| &*row.name))
            .chain(compiler_owned().bare.iter().map(|(name, _)| name.as_str()));
        for name in written {
            if names.contains(&name) {
                defect(1, format_args!("`{name}` names two built-in types"));
            }
            names.push(name);
        }
        names
    })
}

pub(super) fn is_reserved_type_name<M: Materializer>(
    meter: &M,
    name: &str,
) -> Result<bool, M::Error> {
    for reserved in reserved_type_names() {
        meter.work(1)?;
        if meter.text_eq(name, reserved)? {
            return Ok(true);
        }
    }
    Ok(false)
}
