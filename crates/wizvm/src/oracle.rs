//! The typing as an oracle, in test and fuzz builds: after an instruction writes a register, the
//! value there is one of the type the verifier gave it. A run of an accepted image that breaks this
//! is a verifier or lowering defect, as engines fuzz validators against interpreters.

use wizexec::interp::value::Value;
use wizir::code::{Rep, Shape, TypeId, Types};
use wizir::prelude::{FAULT, SECRET};
use wizir::run_world::RunWorld;

/// How deep into a value, and how many elements of a sequence, the check looks.
const DEPTH: u32 = 6;
const ELEMENTS: usize = 8;

/// What a declaration's type parameters stand for while its fields are checked, and what the
/// enclosing scope's do; the body's own are abstract and hold anything.
#[derive(Clone, Copy)]
struct Scope<'scope> {
    args: &'scope [TypeId],
    outer: Option<&'scope Self>,
}

/// Whether `value` is a value of `ty`, excluding places already moved from a cleanup owner.
pub(crate) fn conforms(
    types: &Types,
    world: &RunWorld,
    value: &Value,
    ty: TypeId,
    moved: &[Vec<u32>],
) -> bool {
    let mut fields = Fields {
        moved,
        path: Vec::new(),
    };
    Check { types, world }.value(value, ty, None, DEPTH, &mut fields)
}

struct Check<'check> {
    types: &'check Types,
    world: &'check RunWorld,
}

struct Fields<'moved> {
    moved: &'moved [Vec<u32>],
    path: Vec<u32>,
}

impl Check<'_> {
    fn field(
        &self,
        value: &Value,
        ty: TypeId,
        scope: Option<&Scope<'_>>,
        depth: u32,
        index: usize,
        fields: &mut Fields<'_>,
    ) -> bool {
        if fields.moved.is_empty() {
            return self.value(value, ty, scope, depth, fields);
        }
        fields.path.push(index as u32);
        let fits = self.value(value, ty, scope, depth, fields);
        fields.path.pop();
        fits
    }

    fn value(
        &self,
        value: &Value,
        ty: TypeId,
        scope: Option<&Scope<'_>>,
        depth: u32,
        fields: &mut Fields<'_>,
    ) -> bool {
        if matches!(value, Value::Unit) && fields.moved.contains(&fields.path) {
            return true;
        }
        let Some(shape) = self.types.get(ty) else {
            return false;
        };
        if depth == 0 {
            return true;
        }
        let depth = depth - 1;
        match (shape, value) {
            (Shape::Param(index), value) => match scope {
                Some(scope) => scope
                    .args
                    .get(*index as usize)
                    .is_some_and(|&arg| self.value(value, arg, scope.outer, depth + 1, fields)),
                None => true,
            },
            (Shape::Int, Value::Int(_))
            | (Shape::Float, Value::Float(_))
            | (Shape::Bool, Value::Bool(_))
            | (Shape::Unit, Value::Unit)
            | (Shape::Str, Value::Str(_))
            | (Shape::Bytes, Value::Bytes(_))
            | (Shape::Map(..), Value::Map(_))
            | (Shape::Set(_), Value::Set(_))
            | (Shape::Deque(_), Value::Deque(_))
            | (Shape::Heap(_), Value::Heap(_))
            | (Shape::Task(_), Value::Task(_))
            | (Shape::Chan(_), Value::Chan(_))
            | (Shape::Closure(..), Value::Closure(_))
            | (
                Shape::Callable(..),
                Value::Fn(_)
                | Value::Closure(_)
                | Value::Builtin(_)
                | Value::StructCtor(_)
                | Value::VariantCtor(..),
            ) => true,
            (Shape::Fixed(kind), Value::Fixed(fixed)) => fixed.kind() == *kind,
            (Shape::Raw(kind), Value::Raw(raw)) => raw.kind() == *kind,
            (Shape::List(element), Value::List(items)) => {
                (0..items.len().min(ELEMENTS)).all(|at| {
                    items
                        .get(at)
                        .is_some_and(|item| self.field(&item, *element, scope, depth, at, fields))
                })
            }
            (Shape::Tuple(parts), Value::Tuple(block)) => {
                block.len() == parts.len()
                    && parts
                        .iter()
                        .zip(block.iter())
                        .enumerate()
                        .all(|(index, (&part, field))| {
                            self.field(field, part, scope, depth, index, fields)
                        })
            }
            (Shape::Dict(..), Value::Tuple(block)) => matches!(block.first(), Some(Value::Int(_))),
            (Shape::Struct(id, _), Value::Fault(_)) => *id == FAULT,
            (Shape::Struct(id, _), Value::Secret(_)) => *id == SECRET,
            (Shape::Struct(id, args), Value::Host(handle)) => {
                handle.id() == *id
                    && match handle.delegated() {
                        Some(held) => {
                            matches!(args.as_slice(), [ty] if self.value(held, *ty, scope, depth, fields))
                        }
                        None => args.is_empty(),
                    }
            }
            (Shape::Struct(id, args), Value::Struct(block)) => {
                let Some(info) = self.world.structs.get(id.0 as usize) else {
                    return false;
                };
                let inner = Scope { args, outer: scope };
                Rep::of_struct(*id).is_block()
                    && block.id() == id.0
                    && block.len() == info.field_types.len()
                    && info.field_types.iter().zip(block.iter()).enumerate().all(
                        |(index, (&field, held))| {
                            self.field(held, field, Some(&inner), depth, index, fields)
                        },
                    )
            }
            (Shape::Enum(id, args), Value::Enum(block)) => {
                let Some(payload) = self
                    .world
                    .enums
                    .get(id.0 as usize)
                    .and_then(|info| info.payloads.get(block.variant() as usize))
                else {
                    return false;
                };
                let inner = Scope { args, outer: scope };
                block.id() == id.0
                    && block.len() == payload.len()
                    && payload.iter().zip(block.iter()).enumerate().all(
                        |(index, (&field, held))| {
                            self.field(held, field, Some(&inner), depth, index, fields)
                        },
                    )
            }
            _ => false,
        }
    }
}
