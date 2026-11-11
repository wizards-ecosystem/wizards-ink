use std::collections::VecDeque;

use crate::check::types::FnId;
use crate::check::world::World;

use super::{Capture, Value};

/// The plan of a `close`'s own argument still whole when that `close` fails: its fields', never
/// the same `close` again.
pub(crate) fn argument_plan(value: Value, world: &World) -> VecDeque<(FnId, Value)> {
    let Value::Struct { fields, .. } = value else {
        unreachable!("a close argument is its resource's constructor")
    };
    cleanup_values(fields.to_vec(), world)
}

pub(crate) fn cleanup_values(values: Vec<Value>, world: &World) -> VecDeque<(FnId, Value)> {
    let mut leaves = VecDeque::new();
    for value in values.into_iter().rev() {
        leaves.extend(cleanup_plan(value, world, &[]));
    }
    leaves
}

/// The resource leaves abandoned by one value, in deterministic cleanup order.
pub(crate) fn cleanup_plan(
    value: Value,
    world: &World,
    moved: &[Vec<u32>],
) -> VecDeque<(FnId, Value)> {
    if moved.iter().any(Vec::is_empty) {
        return VecDeque::new();
    }
    let mut leaves = VecDeque::new();
    let mut work = vec![(value, moved.to_vec())];
    while let Some((value, moved)) = work.pop() {
        match value {
            Value::Tuple(values) => push_children(&mut work, values.iter(), &moved),
            Value::List(values) => push_children(&mut work, values.iter(), &[]),
            Value::Map(map) => {
                for (key, value) in map.iter() {
                    work.push((key.to_value(), Vec::new()));
                    work.push((value.clone(), Vec::new()));
                }
            }
            Value::Deque(values) => push_children(&mut work, values.iter(), &[]),
            Value::Heap(values) => push_children(&mut work, values.iter(), &[]),
            Value::Struct { id, fields } => {
                let info = world.struct_info(id);
                if info.resource {
                    leaves.push_back((
                        info.close.expect("checked resource close"),
                        Value::Struct { id, fields },
                    ));
                } else {
                    push_children(&mut work, fields.iter(), &moved);
                }
            }
            Value::Enum { payload, .. } => push_children(&mut work, payload.iter(), &moved),
            Value::Closure(closure) => {
                let captures: Vec<Value> = closure.captures.iter().map(Capture::read).collect();
                push_children(&mut work, captures.iter(), &[]);
            }
            Value::Int(_)
            | Value::Float(_)
            | Value::Fixed(_)
            | Value::Raw(_)
            | Value::Bool(_)
            | Value::Unit
            | Value::Str(_)
            | Value::Bytes(_)
            | Value::Set(_)
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _)
            | Value::Task(_)
            | Value::Lease(_)
            | Value::Chan(_)
            | Value::Secret(_)
            | Value::Fault(_) => {}
        }
    }
    leaves
}

fn push_children<'values>(
    work: &mut Vec<(Value, Vec<Vec<u32>>)>,
    values: impl Iterator<Item = &'values Value>,
    moved: &[Vec<u32>],
) {
    for (index, value) in values.enumerate() {
        let index = index as u32;
        if moved.iter().any(|path| path.as_slice() == [index]) {
            continue;
        }
        let below = moved
            .iter()
            .filter(|path| path.first() == Some(&index) && path.len() > 1)
            .map(|path| path[1..].to_vec())
            .collect();
        work.push((value.clone(), below));
    }
}
