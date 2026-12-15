use std::fmt;

use wizir::ids::EnumId;
use wizir::numeric::IntKind;

use super::{MapKey, SliceRequest, Value, ValueProjection, WzBytes, WzList};

#[derive(Debug)]
pub enum PlaceStep {
    Field(u32),
    /// A payload field of an enum value of that variant.
    Payload(u32, u32),
    Index(i64),
    Key(MapKey),
    Slice(SliceRequest),
}

#[derive(Debug)]
pub enum PlaceError {
    Invalid,
    InvalidProjection(&'static str),
    Vacancy,
    Index { at: i64, len: usize },
    Slice(String),
    MissingKey,
}

impl fmt::Display for PlaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => formatter.write_str("invalid WIR place projection"),
            Self::InvalidProjection(message) => formatter.write_str(message),
            Self::Vacancy => formatter.write_str("invalid list vacancy"),
            Self::Index { at, len } => {
                write!(formatter, "index {at} is out of bounds (length {len})")
            }
            Self::Slice(message) => formatter.write_str(message),
            Self::MissingKey => formatter.write_str("no value for this key"),
        }
    }
}

/// A payload projected from an enum value of another variant: a malformed image, which the verifier
/// cannot refuse since a value's variant is known only as it runs.
pub const INVALID_VARIANT: &str = "invalid WIR variant";

fn checked_index(at: i64, len: usize) -> Result<usize, PlaceError> {
    usize::try_from(at)
        .ok()
        .filter(|index| *index < len)
        .ok_or(PlaceError::Index { at, len })
}

impl Value {
    pub fn extend_projection(
        &self,
        path: &mut Vec<ValueProjection>,
        step: PlaceStep,
    ) -> Result<(), PlaceError> {
        let field = matches!(step, PlaceStep::Field(_) | PlaceStep::Payload(..));
        let projection = match step {
            PlaceStep::Field(field) => ValueProjection::Field(field as usize),
            PlaceStep::Payload(variant, field) => {
                let selected = self
                    .select_value(path)
                    .is_some_and(|value| value.is_variant(variant));
                if !selected {
                    return Err(PlaceError::InvalidProjection(INVALID_VARIANT));
                }
                ValueProjection::Field(field as usize)
            }
            PlaceStep::Index(at) => {
                let len = self
                    .selected_len(path)
                    .ok_or(PlaceError::InvalidProjection("invalid WIR index base"))?;
                ValueProjection::Index(checked_index(at, len)?)
            }
            PlaceStep::Key(key) => ValueProjection::Key(key),
            PlaceStep::Slice(request) => {
                let len = self
                    .selected_len(path)
                    .ok_or(PlaceError::InvalidProjection("invalid WIR slice base"))?;
                let (start, end) = request.bounds(len).map_err(PlaceError::Slice)?;
                ValueProjection::Slice(start, end)
            }
        };
        path.push(projection);
        if self.has_selected(path) {
            return Ok(());
        }
        path.pop();
        if field {
            Err(PlaceError::InvalidProjection(
                "invalid WIR field projection",
            ))
        } else {
            Err(PlaceError::MissingKey)
        }
    }

    pub fn retire_vacancy(&mut self, steps: &[PlaceStep]) -> Result<(), PlaceError> {
        let mut resolved = Vec::with_capacity(steps.len());
        for step in steps {
            resolved.push(match step {
                PlaceStep::Field(field) | PlaceStep::Payload(_, field) => {
                    ValueProjection::Field(*field as usize)
                }
                PlaceStep::Index(index) => ValueProjection::Index(
                    usize::try_from(*index).map_err(|_| PlaceError::Vacancy)?,
                ),
                PlaceStep::Key(key) => ValueProjection::Key(key.clone()),
                PlaceStep::Slice(range) => {
                    let len = self.selected_len(&resolved).ok_or(PlaceError::Vacancy)?;
                    let (start, end) = range.bounds(len).map_err(PlaceError::Slice)?;
                    ValueProjection::Slice(start, end)
                }
            });
        }
        if self.remove_selected_vacancy(&resolved) {
            Ok(())
        } else {
            Err(PlaceError::Vacancy)
        }
    }

    pub(crate) fn visit_place<T>(
        &self,
        steps: &[PlaceStep],
        visit: impl FnOnce(&Self) -> T,
    ) -> Result<T, PlaceError> {
        self.visit_projection(steps, None, visit)
    }

    // A value lookup returns Option<V>. A place must name an occupied entry.
    pub(crate) fn visit_projection<T>(
        &self,
        steps: &[PlaceStep],
        option: Option<EnumId>,
        visit: impl FnOnce(&Self) -> T,
    ) -> Result<T, PlaceError> {
        let Some((first, rest)) = steps.split_first() else {
            return Ok(visit(self));
        };
        match (first, self) {
            (PlaceStep::Field(field), value) => value
                .field(*field)
                .ok_or(PlaceError::Invalid)?
                .visit_projection(rest, option, visit),
            (PlaceStep::Payload(variant, field), value) => value
                .payload(*variant, *field)
                .ok_or(PlaceError::InvalidProjection(INVALID_VARIANT))?
                .visit_projection(rest, option, visit),
            (PlaceStep::Index(at), value @ (Self::List(_) | Self::Bytes(_))) => {
                let len = value.selected_len(&[]).ok_or(PlaceError::Invalid)?;
                checked_index(*at, len)?;
                let item = value
                    .index_at(*at)
                    .ok_or(PlaceError::Invalid)?
                    .map_err(|_| PlaceError::Invalid)?;
                item.visit_projection(rest, option, visit)
            }
            (PlaceStep::Key(key), Self::Map(map)) => {
                let found = map.get(key);
                if let Some(id) = option {
                    Self::new_enum(id, u32::from(found.is_none()), found.cloned())
                        .visit_projection(rest, option, visit)
                } else {
                    found
                        .ok_or(PlaceError::MissingKey)?
                        .visit_place(rest, visit)
                }
            }
            (PlaceStep::Slice(request), sequence @ (Self::Bytes(_) | Self::List(_))) => request
                .sequence(sequence)
                .map_err(PlaceError::Slice)?
                .visit_projection(rest, option, visit),
            _ => Err(PlaceError::Invalid),
        }
    }

    /// A last-use load can leave the original field in a shared block. A writeback needs a vacancy.
    pub fn take_load(&mut self, steps: &[PlaceStep]) -> Result<Self, PlaceError> {
        let mut value = &*self;
        let mut path = Vec::with_capacity(steps.len());
        for step in steps {
            let field = match *step {
                PlaceStep::Field(field) => field,
                PlaceStep::Payload(variant, field) => {
                    if !value.is_variant(variant) {
                        return Err(PlaceError::InvalidProjection(INVALID_VARIANT));
                    }
                    field
                }
                _ => return self.take_place(steps),
            };
            value = value.field(field).ok_or(PlaceError::Invalid)?;
            path.push(field);
        }
        self.take_validated_fields(&path).ok_or(PlaceError::Invalid)
    }

    pub fn take_place(&mut self, steps: &[PlaceStep]) -> Result<Self, PlaceError> {
        let Some((first, rest)) = steps.split_first() else {
            return Ok(std::mem::replace(self, Self::unit()));
        };
        match (first, self) {
            (PlaceStep::Field(field), target) => target
                .field_mut(*field)
                .ok_or(PlaceError::Invalid)?
                .take_place(rest),
            (PlaceStep::Payload(variant, field), target) => target
                .payload_mut(*variant, *field)
                .ok_or(PlaceError::InvalidProjection(INVALID_VARIANT))?
                .take_place(rest),
            (PlaceStep::Index(at), Self::List(items)) => {
                let index = checked_index(*at, items.len())?;
                if rest.is_empty() {
                    Ok(items.take(index))
                } else {
                    items
                        .get_mut(index)
                        .ok_or(PlaceError::Invalid)?
                        .take_place(rest)
                }
            }
            (PlaceStep::Key(key), Self::Map(map)) => map
                .make_mut()
                .get_mut(key)
                .ok_or(PlaceError::MissingKey)?
                .take_place(rest),
            (PlaceStep::Slice(request), Self::List(items)) => {
                let (start, end) = request.bounds(items.len()).map_err(PlaceError::Slice)?;
                let selected = (start..end).map(|index| items.take(index)).collect();
                let mut window = Self::List(WzList::new(selected));
                if rest.is_empty() {
                    return Ok(window);
                }
                let taken = window.take_place(rest);
                let Self::List(segment) = window else {
                    unreachable!("the window stays a list")
                };
                items.replace_range(start..end, segment);
                taken
            }
            (PlaceStep::Index(_) | PlaceStep::Slice(_), value @ Self::Bytes(_)) => {
                value.visit_place(steps, Self::clone)
            }
            _ => Err(PlaceError::Invalid),
        }
    }

    pub fn write_place(
        &mut self,
        steps: &[PlaceStep],
        new: &mut Option<Self>,
    ) -> Result<(), PlaceError> {
        let Some((first, rest)) = steps.split_first() else {
            *self = new.take().ok_or(PlaceError::Invalid)?;
            return Ok(());
        };
        match (first, self) {
            (PlaceStep::Field(field), target) => target
                .field_mut(*field)
                .ok_or(PlaceError::Invalid)?
                .write_place(rest, new),
            (PlaceStep::Payload(variant, field), target) => target
                .payload_mut(*variant, *field)
                .ok_or(PlaceError::InvalidProjection(INVALID_VARIANT))?
                .write_place(rest, new),
            (PlaceStep::Index(at), Self::List(items)) => {
                let index = checked_index(*at, items.len())?;
                if rest.is_empty() {
                    items.set(index, new.take().ok_or(PlaceError::Invalid)?);
                    Ok(())
                } else {
                    items
                        .get_mut(index)
                        .ok_or(PlaceError::Invalid)?
                        .write_place(rest, new)
                }
            }
            (PlaceStep::Key(key), Self::Map(map)) => {
                let map = map.make_mut();
                let value = if rest.is_empty() {
                    new.take().ok_or(PlaceError::Invalid)?
                } else {
                    let mut inner = map.get(key).cloned().ok_or(PlaceError::MissingKey)?;
                    inner.write_place(rest, new)?;
                    inner
                };
                map.insert(key.clone(), value);
                Ok(())
            }
            (PlaceStep::Slice(request), Self::List(items)) => {
                let (start, end) = request.bounds(items.len()).map_err(PlaceError::Slice)?;
                let segment = if rest.is_empty() {
                    let Some(Self::List(_)) = new.as_ref() else {
                        return Err(PlaceError::Invalid);
                    };
                    let Some(Self::List(segment)) = new.take() else {
                        unreachable!()
                    };
                    segment
                } else {
                    let mut inner = Self::List(items.slice(start, end));
                    inner.write_place(rest, new)?;
                    let Self::List(segment) = inner else {
                        unreachable!("the window stays a list")
                    };
                    segment
                };
                items.replace_range(start..end, segment);
                Ok(())
            }
            (PlaceStep::Index(_) | PlaceStep::Slice(_), Self::Bytes(bytes)) => {
                write_bytes(bytes, steps, new)
            }
            _ => Err(PlaceError::Invalid),
        }
    }
}

fn write_bytes(
    bytes: &mut WzBytes,
    steps: &[PlaceStep],
    new: &mut Option<Value>,
) -> Result<(), PlaceError> {
    let mut start = 0;
    let mut end = bytes.len();
    let mut steps = steps;
    while let [PlaceStep::Slice(request), rest @ ..] = steps {
        let (lower, upper) = request.bounds(end - start).map_err(PlaceError::Slice)?;
        end = start + upper;
        start += lower;
        steps = rest;
    }
    match steps {
        [] => {
            let Some(Value::Bytes(_)) = new.as_ref() else {
                return Err(PlaceError::Invalid);
            };
            let Some(Value::Bytes(segment)) = new.take() else {
                unreachable!()
            };
            bytes.replace_range(start..end, segment.as_slice());
        }
        [PlaceStep::Index(at)] => {
            let index = checked_index(*at, end - start)?;
            let Some(value @ Value::Fixed(fixed)) = new.as_ref() else {
                return Err(PlaceError::Invalid);
            };
            if fixed.kind() != IntKind::U8 {
                return Err(PlaceError::Invalid);
            }
            let byte = value.as_byte();
            drop(new.take());
            bytes.as_mut_slice()[start + index] = byte;
        }
        _ => return Err(PlaceError::Invalid),
    }
    Ok(())
}
