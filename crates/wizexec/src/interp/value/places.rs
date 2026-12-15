use std::fmt;

use std::ops::Range;

use crate::execution::{GuestMemory, MemoryCharge, MemoryLimit, TaskKey};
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
    Memory(MemoryLimit),
    Invalid,
    InvalidProjection(&'static str),
    Vacancy,
    Index { at: i64, len: usize },
    Slice(String),
    MissingKey,
}

impl From<MemoryLimit> for PlaceError {
    fn from(value: MemoryLimit) -> Self {
        Self::Memory(value)
    }
}

impl fmt::Display for PlaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(limit) => write!(
                formatter,
                "guest memory limit of {} bytes exceeded",
                limit.limit
            ),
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

    /// A last-use load can leave the original field in a shared block. A writeback needs a vacancy.
    pub fn take_load(
        &mut self,
        steps: &[PlaceStep],
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<Self, PlaceError> {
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
                _ => return self.take_place(steps, memory, task),
            };
            value = value.field(field).ok_or(PlaceError::Invalid)?;
            path.push(field);
        }
        self.take_validated_fields(&path).ok_or(PlaceError::Invalid)
    }

    pub fn take_place(
        &mut self,
        steps: &[PlaceStep],
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<Self, PlaceError> {
        self.edit_place(steps, Edit::Take, memory, task)
    }

    pub fn write_place(
        &mut self,
        steps: &[PlaceStep],
        new: &mut Option<Self>,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), PlaceError> {
        self.edit_place(steps, Edit::Write(new), memory, task)
            .map(drop)
    }

    pub fn retire_vacancy(
        &mut self,
        steps: &[PlaceStep],
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<(), PlaceError> {
        self.edit_place(steps, Edit::Retire, memory, task).map(drop)
    }

    fn edit_place(
        &mut self,
        mut steps: &[PlaceStep],
        edit: Edit<'_>,
        memory: &GuestMemory,
        task: TaskKey,
    ) -> Result<Self, PlaceError> {
        let reserve = |bytes| memory.reserve(task, bytes).map(Some);
        let mut target = self;
        while let Some((step, rest)) = steps.split_first() {
            target = match (step, target) {
                (PlaceStep::Field(index) | PlaceStep::Payload(_, index), value) => {
                    if let PlaceStep::Payload(variant, _) = step
                        && value.payload(*variant, *index).is_none()
                    {
                        return Err(PlaceError::InvalidProjection(INVALID_VARIANT));
                    }
                    let (Self::Struct(fields) | Self::Enum(fields) | Self::Tuple(fields)) = value
                    else {
                        return Err(PlaceError::Invalid);
                    };
                    fields
                        .try_make_mut(memory, task)?
                        .get_mut(*index as usize)
                        .ok_or(PlaceError::Invalid)?
                }
                (PlaceStep::Key(key), Self::Map(map)) => {
                    let present = map.contains(key);
                    if rest.is_empty()
                        && let Edit::Write(new) = edit
                    {
                        map.prepare_write(usize::from(!present), reserve)?;
                        map.make_mut()
                            .insert(key.clone(), new.take().ok_or(PlaceError::Invalid)?);
                        return Ok(Self::unit());
                    }
                    if !present {
                        return Err(PlaceError::MissingKey);
                    }
                    map.prepare_write(0, reserve)?;
                    map.make_mut().get_mut(key).ok_or(PlaceError::MissingKey)?
                }
                (PlaceStep::Slice(_) | PlaceStep::Index(_), Self::List(items)) => {
                    let (range, remaining) = window(steps, items.len())?;
                    let Some((PlaceStep::Index(at), tail)) = remaining.split_first() else {
                        if !remaining.is_empty() {
                            return Err(PlaceError::Invalid);
                        }
                        return edit.list_range(items, range, reserve);
                    };
                    let at = range.start + checked_index(*at, range.len())?;
                    if tail.is_empty() {
                        return edit.list_element(items, at, reserve);
                    }
                    items.prepare_write(0, None, reserve)?;
                    target = items.get_mut(at).ok_or(PlaceError::Invalid)?;
                    steps = tail;
                    continue;
                }
                (PlaceStep::Slice(_) | PlaceStep::Index(_), Self::Bytes(bytes)) => {
                    let (range, remaining) = window(steps, bytes.len())?;
                    return edit.bytes(bytes, range, remaining, reserve);
                }
                _ => return Err(PlaceError::Invalid),
            };
            steps = rest;
        }
        match edit {
            Edit::Take => Ok(std::mem::replace(target, Self::unit())),
            Edit::Write(new) => {
                *target = new.take().ok_or(PlaceError::Invalid)?;
                Ok(Self::unit())
            }
            Edit::Retire => Err(PlaceError::Vacancy),
        }
    }
}

fn window(mut steps: &[PlaceStep], len: usize) -> Result<(Range<usize>, &[PlaceStep]), PlaceError> {
    let mut range = 0..len;
    while let [PlaceStep::Slice(request), rest @ ..] = steps {
        let (start, end) = request.bounds(range.len()).map_err(PlaceError::Slice)?;
        range = range.start + start..range.start + end;
        steps = rest;
    }
    Ok((range, steps))
}

enum Edit<'input> {
    Take,
    Write(&'input mut Option<Value>),
    Retire,
}

impl Edit<'_> {
    fn list_element(
        self,
        items: &mut WzList,
        at: usize,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, MemoryLimit>,
    ) -> Result<Value, PlaceError> {
        match self {
            Self::Take => {
                if items.flat().is_none() {
                    items.prepare_write(0, None, reserve)?;
                }
                return Ok(items.take(at));
            }
            Self::Write(new) => {
                items.prepare_set(new.as_ref().ok_or(PlaceError::Invalid)?, reserve)?;
                items.set(at, new.take().expect("the checked element"));
            }
            Self::Retire => {
                if !matches!(items.get(at).as_deref(), Some(Value::Unit)) {
                    return Err(PlaceError::Vacancy);
                }
                items.prepare_write(0, None, reserve)?;
                drop(items.remove(at));
            }
        }
        Ok(Value::unit())
    }

    fn list_range(
        self,
        items: &mut WzList,
        range: Range<usize>,
        reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, MemoryLimit>,
    ) -> Result<Value, PlaceError> {
        match self {
            Self::Take => {
                let flat = items.flat();
                if flat.is_none() {
                    items.prepare_write(0, None, &reserve)?;
                }
                let values = range.map(|at| items.take(at));
                Ok(Value::List(WzList::try_from_values(values, flat, reserve)?))
            }
            Self::Write(new) => {
                let Some(Value::List(segment)) = new.as_ref() else {
                    return Err(PlaceError::Invalid);
                };
                items.prepare_splice(range.len(), segment, reserve)?;
                let Some(Value::List(segment)) = new.take() else {
                    unreachable!("the checked replacement")
                };
                items.replace_range(range, segment);
                Ok(Value::unit())
            }
            Self::Retire => Err(PlaceError::Vacancy),
        }
    }

    fn bytes(
        self,
        bytes: &mut WzBytes,
        range: Range<usize>,
        rest: &[PlaceStep],
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, MemoryLimit>,
    ) -> Result<Value, PlaceError> {
        match (rest, self) {
            ([], Self::Take) => return Ok(Value::Bytes(bytes.slice(range.start, range.end))),
            ([], Self::Write(new)) => {
                let Some(Value::Bytes(segment)) = new.as_ref() else {
                    return Err(PlaceError::Invalid);
                };
                bytes.prepare_write(segment.len().saturating_sub(range.len()), reserve)?;
                bytes.replace_range(range, segment.as_slice());
                drop(new.take());
            }
            ([PlaceStep::Index(at)], edit) => {
                let index = range.start + checked_index(*at, range.len())?;
                match edit {
                    Self::Take => return Ok(Value::byte(bytes.as_slice()[index])),
                    Self::Write(new) => {
                        let Some(Value::Fixed(fixed)) = new.as_ref() else {
                            return Err(PlaceError::Invalid);
                        };
                        if fixed.kind() != IntKind::U8 {
                            return Err(PlaceError::Invalid);
                        }
                        bytes.prepare_write(0, reserve)?;
                        bytes.as_mut_slice()[index] = fixed.bits() as u8;
                        drop(new.take());
                    }
                    Self::Retire => return Err(PlaceError::Vacancy),
                }
            }
            _ => return Err(PlaceError::Invalid),
        }
        Ok(Value::unit())
    }
}
