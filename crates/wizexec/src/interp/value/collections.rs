mod ordered;

pub use ordered::{WzMap, WzSet};

use crate::execution::MemoryCharge;
use crate::interp::heap::BlockSlot;
use wizir::ids::StructId;

use super::Value;

#[derive(Clone, Copy, Debug)]
pub struct SliceRequest {
    start: i64,
    end: i64,
    inclusive: bool,
}

impl SliceRequest {
    pub(crate) fn new(start: i64, end: i64, inclusive: bool) -> Self {
        Self {
            start,
            end,
            inclusive,
        }
    }

    pub(crate) fn text(self, text: &str, bytes: bool) -> Result<&str, String> {
        if bytes {
            let (start, end) = self.bounds(text.len())?;
            return text
                .get(start..end)
                .ok_or_else(|| format!("byte_slice {} splits a character", self.shown()));
        }
        let Some((start, end)) = self.requested_bounds() else {
            return Err(self.invalid(text.chars().count()));
        };
        let mut byte_start = None;
        let mut char_count = 0;
        for (position, offset) in text
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(text.len()))
            .enumerate()
        {
            char_count = position;
            if position == start {
                byte_start = Some(offset);
            }
            if position == end {
                return Ok(&text[byte_start.expect("the start precedes the end")..offset]);
            }
        }
        Err(self.invalid(char_count))
    }

    pub fn from_value(range: &Value, range_id: StructId) -> Option<Self> {
        let Value::Struct(fields) = range else {
            return None;
        };
        let [Value::Int(start), Value::Int(end), Value::Bool(inclusive)] = &fields[..] else {
            return None;
        };
        (fields.id() == range_id.0).then_some(Self::new(*start, *end, *inclusive))
    }

    pub(crate) fn sequence(self, value: &Value) -> Result<Value, String> {
        match value {
            Value::List(items) => {
                let (start, end) = self.bounds(items.len())?;
                Ok(Value::List(items.slice(start, end)))
            }
            Value::Bytes(bytes) => {
                let (start, end) = self.bounds(bytes.len())?;
                Ok(Value::Bytes(bytes.slice(start, end)))
            }
            _ => unreachable!("slice base type survived checking"),
        }
    }

    fn requested_bounds(self) -> Option<(usize, usize)> {
        if self.start > self.end {
            return None;
        }
        let end = if self.inclusive {
            self.end.checked_add(1)?
        } else {
            self.end
        };
        usize::try_from(self.start)
            .ok()
            .zip(usize::try_from(end).ok())
            .filter(|(start, end)| start <= end)
    }

    pub(crate) fn bounds(self, len: usize) -> Result<(usize, usize), String> {
        self.requested_bounds()
            .filter(|(_, end)| *end <= len)
            .ok_or_else(|| self.invalid(len))
    }

    fn invalid(self, len: usize) -> String {
        format!("slice {} is out of bounds (length {len})", self.shown())
    }

    fn shown(self) -> String {
        let operator = if self.inclusive { "..=" } else { ".." };
        format!("{}{operator}{}", self.start, self.end)
    }
}

pub fn slice_sequence(value: &Value, range: &Value, range_id: StructId) -> Result<Value, String> {
    slice_request(range, range_id).sequence(value)
}

pub fn slice_string<'text>(
    text: &'text str,
    range: &Value,
    range_id: StructId,
    bytes: bool,
) -> Result<&'text str, String> {
    slice_request(range, range_id).text(text, bytes)
}

pub fn range_slice_bounds(
    range: &Value,
    range_id: StructId,
    len: usize,
) -> Result<(usize, usize), String> {
    slice_request(range, range_id).bounds(len)
}

impl Value {
    pub fn prepare_queue<E>(
        &mut self,
        additional: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        macro_rules! prepare {
            ($items:expr) => {{
                let items = $items;
                let len = items.len();
                let required = len.saturating_add(additional);
                let current = if items.is_unique() {
                    items.capacity()
                } else {
                    len
                };
                let capacity = if current < required {
                    current.saturating_mul(2).max(4).max(required)
                } else {
                    current
                };
                items.prepare_storage(
                    capacity.saturating_mul(size_of::<Value>()),
                    reserve,
                    |before| {
                        let mut copy = Vec::with_capacity(capacity);
                        copy.extend(before.iter().cloned());
                        copy.into()
                    },
                )?;
                if items.capacity() < capacity {
                    items.make_mut().reserve_exact(capacity - len);
                }
                items.storage_committed(items.capacity().saturating_mul(size_of::<Value>()));
            }};
        }
        match self {
            Self::Heap(items) => prepare!(items),
            Self::Deque(items) => prepare!(items),
            _ => unreachable!("a queue operation has a Heap or Deque receiver"),
        }
        Ok(())
    }
}

pub fn iter_len(value: &Value) -> usize {
    match value {
        Value::List(items) => items.len(),
        // A map and a set walk physical positions; `iter_advance` skips tombstones ([ADR-0095]).
        Value::Map(map) => map.physical_len(),
        Value::Set(set) => set.physical_len(),
        Value::Deque(items) => items.len(),
        Value::Bytes(bytes) => bytes.len(),
        other => unreachable!("iterating {other:?} survived checking"),
    }
}

pub fn live_iteration_position(value: &Value, at: usize) -> bool {
    matches!(
        value,
        Value::List(_) | Value::Map(_) | Value::Set(_) | Value::Deque(_) | Value::Bytes(_)
    ) && at < iter_len(value)
        && iter_advance(value, at) == at
}

/// The first position at or after `at` that holds an element, which only the tombstoned
/// containers answer with anything but `at`.
pub fn iter_advance(value: &Value, at: usize) -> usize {
    match value {
        Value::Map(map) => map.live_at_or_after(at),
        Value::Set(set) => set.live_at_or_after(at),
        _ => at,
    }
}

pub fn take_iter_element(value: &mut Value, at: usize) -> Value {
    try_take_iter_element(value, at, |_| Ok::<_, std::convert::Infallible>(None)).unwrap()
}

pub fn try_take_iter_element<E>(
    value: &mut Value,
    at: usize,
    reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
) -> Result<Value, E> {
    Ok(match value {
        Value::List(items) => items.take(at),
        Value::Map(map) => {
            let pair = BlockSlot::<2>::reserve(&reserve)?;
            let key = map.entry_at(at).0.try_to_value(reserve)?;
            pair.pair(key, map.make_mut().take_value_at(at))
        }
        Value::Deque(items) => std::mem::replace(&mut items.make_mut()[at], Value::unit()),
        Value::Set(_) | Value::Bytes(_) => try_iter_element(value, at, reserve)?,
        other => unreachable!("iterating {other:?} survived checking"),
    })
}

pub fn iter_element(value: &Value, at: usize) -> Value {
    try_iter_element(value, at, |_| Ok::<_, std::convert::Infallible>(None)).unwrap()
}

pub fn try_iter_element<E>(
    value: &Value,
    at: usize,
    reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
) -> Result<Value, E> {
    Ok(match value {
        Value::List(items) => items.get(at).expect("an iterated position").into_owned(),
        Value::Map(map) => {
            let (key, value) = map.entry_at(at);
            BlockSlot::<2>::reserve(&reserve)?.pair(key.try_to_value(reserve)?, value.clone())
        }
        Value::Set(set) => set.element_at(at).try_to_value(reserve)?,
        Value::Deque(items) => items[at].clone(),
        Value::Bytes(bytes) => Value::byte(bytes.as_slice()[at]),
        other => unreachable!("iterating {other:?} survived checking"),
    })
}

fn slice_request(range: &Value, range_id: StructId) -> SliceRequest {
    SliceRequest::from_value(range, range_id).expect("slice index type survived checking")
}
