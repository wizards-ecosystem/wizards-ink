use std::collections::VecDeque;

use wizir::ids::Close;
use wizir::ids::StructId;
use wizir::run_world::RunWorld;

use super::{Capture, Value};
use crate::interp::heap::{retirements_pending, take_retired};

/// What retiring identities owned, in handover order, including nested retirements.
pub fn retired_leaves(world: &RunWorld) -> VecDeque<(Close, Value)> {
    let mut leaves = VecDeque::new();
    while retirements_pending() {
        for value in take_retired() {
            leaves.extend(cleanup_plan(value, world, &[]));
        }
    }
    leaves
}

/// The plan of a `close`'s own argument still whole when that `close` fails: its fields', never
/// the same `close` again.
pub fn argument_plan(value: Value, world: &RunWorld) -> VecDeque<(Close, Value)> {
    if matches!(value, Value::Host(_)) {
        return VecDeque::new();
    }
    let Value::Struct(fields) = value else {
        unreachable!("a close argument is its resource's constructor")
    };
    cleanup_values(fields.to_vec(), world)
}

pub fn cleanup_values(values: Vec<Value>, world: &RunWorld) -> VecDeque<(Close, Value)> {
    let mut leaves = VecDeque::new();
    for value in values.into_iter().rev() {
        leaves.extend(cleanup_plan(value, world, &[]));
    }
    leaves
}

/// What a planned owner abandons: an owner whose static type holds no resource is only released.
pub fn owned_plan(
    value: Value,
    world: &RunWorld,
    moved: &[Vec<u32>],
    holds_resource: bool,
) -> VecDeque<(Close, Value)> {
    if holds_resource {
        cleanup_plan(value, world, moved)
    } else {
        VecDeque::new()
    }
}

/// The resource leaves abandoned by one value, in deterministic cleanup order.
pub fn cleanup_plan(
    value: Value,
    world: &RunWorld,
    moved: &[Vec<u32>],
) -> VecDeque<(Close, Value)> {
    if moved.iter().any(Vec::is_empty) {
        return VecDeque::new();
    }
    let mut leaves = VecDeque::new();
    let mut work = vec![(value, moved.to_vec())];
    let mut visits = 0;
    while let Some((value, moved)) = work.pop() {
        visits += 1;
        match value {
            Value::Tuple(values) => push_children(&mut work, values.iter(), &moved),
            Value::List(values) if values.flat().is_some() => {}
            Value::List(values) => push_children(&mut work, values.general().iter(), &[]),
            Value::Map(map) => {
                for (key, value) in map.iter() {
                    work.push((key.to_value(), Vec::new()));
                    work.push((value.clone(), Vec::new()));
                }
            }
            Value::Deque(values) => push_children(&mut work, values.iter(), &[]),
            Value::Heap(values) => push_children(&mut work, values.iter(), &[]),
            Value::Host(ref handle) => {
                if let Some(close) = world.struct_info(handle.id()).close {
                    leaves.push_back((close, value));
                }
            }
            Value::Struct(fields) => {
                if let Some(close) = world.struct_info(StructId(fields.id())).close {
                    leaves.push_back((close, Value::Struct(fields)));
                } else {
                    push_children(&mut work, fields.iter(), &moved);
                }
            }
            Value::Enum(payload) => push_children(&mut work, payload.iter(), &moved),
            Value::Closure(closure) => {
                let moved_in = closure.captures.iter().filter_map(|capture| match capture {
                    Capture::Snapshot(value) => Some(value),
                    Capture::Cell(_) => None,
                });
                push_children(&mut work, moved_in, &[]);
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
            | Value::Callback(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(_, _)
            | Value::Task(_)
            | Value::Chan(_)
            | Value::Secret(_)
            | Value::Fault(_) => {}
        }
    }
    crate::interp::heap::record_cleanup_visits(visits);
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
