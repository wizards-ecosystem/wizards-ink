//! The prelude and `std` primitives, shared by every backend through [`Host`].

mod bytes;

use std::cmp::Ordering;
use std::collections::VecDeque;

use crate::ast::BinOp;
use crate::check::types::ModuleId;
use crate::check::world::{Builtin, World};
use crate::interp::Panic;
use crate::interp::value::{
    Heap, MapKey, Value, WzBytes, WzList, WzMap, WzSet, WzString, byte_slice_string, checked_float,
    compare_values, float_binary, render_debug, repeat_text, slice_string, values_equal,
};
use crate::numeric::{
    Family, FixedInt, FloatKind, IntFault, IntKind, IntOp, RawFloat, Target, overflow_message,
};
use crate::span::Span;

pub type Outcome = Result<BuiltinSuccess, BuiltinFailure>;
type RawOutcome = Result<(Value, Option<Value>), Box<Panic>>;

/// What a builtin needs from whichever machine is running it.
pub trait Host {
    fn world(&self) -> &World;
    fn driver(&mut self) -> &mut dyn crate::runtime::RuntimeDriver;
    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic>;
}

#[derive(Debug)]
pub struct BuiltinFailure {
    pub panic: Box<Panic>,
    pub owned: Vec<OwnedValue>,
}

#[derive(Debug)]
pub struct BuiltinSuccess {
    pub value: Value,
    pub writeback: Option<Value>,
    pub owned: Vec<OwnedValue>,
}

#[derive(Debug)]
pub struct OwnedValue {
    pub param: usize,
    pub value: Value,
}

#[derive(Default)]
pub(crate) struct RetainMask {
    leading_false: usize,
    values: Vec<bool>,
}

impl RetainMask {
    pub(crate) fn push(&mut self, retained: bool) {
        if self.values.is_empty() {
            if !retained {
                self.leading_false += 1;
                return;
            }
            self.values.resize(self.leading_false, false);
        }
        self.values.push(retained);
    }

    pub(crate) fn as_slice(&self) -> &[bool] {
        &self.values
    }
}

struct BuiltinArgs {
    values: Vec<Value>,
    params: Option<Vec<usize>>,
}

impl BuiltinArgs {
    fn new(values: Vec<Value>, retain: &[bool]) -> Self {
        let params = retain
            .iter()
            .copied()
            .any(std::convert::identity)
            .then(|| (0..values.len()).collect());
        Self { values, params }
    }

    fn pop(&mut self) -> Option<Value> {
        if let Some(params) = &mut self.params {
            params.pop();
        }
        self.values.pop()
    }

    fn swap_remove(&mut self, index: usize) -> Value {
        if let Some(params) = &mut self.params {
            params.swap_remove(index);
        }
        self.values.swap_remove(index)
    }

    fn int(&self, index: usize) -> i64 {
        let Value::Int(value) = self.values[index] else {
            unreachable!("a checked Int argument")
        };
        value
    }

    fn variant(&self, index: usize) -> u32 {
        let Value::Enum { variant, .. } = self.values[index] else {
            unreachable!("a checked enum argument")
        };
        variant
    }

    fn text(&self, index: usize) -> &WzString {
        let Value::Str(text) = &self.values[index] else {
            unreachable!("a checked Str argument")
        };
        text
    }

    fn bytes(&self, index: usize) -> &WzBytes {
        let Value::Bytes(bytes) = &self.values[index] else {
            unreachable!("a checked Bytes argument")
        };
        bytes
    }

    fn list(&self, index: usize) -> &WzList {
        let Value::List(items) = &self.values[index] else {
            unreachable!("a checked List argument")
        };
        items
    }

    fn retained(self, retain: &[bool]) -> Vec<OwnedValue> {
        let Some(params) = self.params else {
            return Vec::new();
        };
        let mut owned: Vec<_> = params
            .into_iter()
            .zip(self.values)
            .filter_map(|(param, value)| {
                retain
                    .get(param)
                    .copied()
                    .unwrap_or(false)
                    .then_some(OwnedValue { param, value })
            })
            .collect();
        owned.sort_by_key(|owned| owned.param);
        owned
    }
}

impl std::ops::Index<usize> for BuiltinArgs {
    type Output = Value;

    fn index(&self, index: usize) -> &Self::Output {
        &self.values[index]
    }
}

impl std::ops::IndexMut<usize> for BuiltinArgs {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.values[index]
    }
}

impl dyn Host + '_ {
    /// One builtin's result plus, for inout builtins, the first argument's new value.
    pub fn builtin(
        &mut self,
        kind: Builtin,
        args: Vec<Value>,
        retain: &[bool],
        module: ModuleId,
        span: Span,
    ) -> Outcome {
        self.driver()
            .observation_site(Some(crate::runtime::observations::SourceSite {
                module: module.0,
                span,
                body: None,
                pc: None,
            }));
        let mut owned = BuiltinArgs::new(args, retain);
        let outcome = match self.builtin_inner(kind, &mut owned, module, span) {
            Ok((value, writeback)) => Ok(BuiltinSuccess {
                value,
                writeback,
                owned: owned.retained(retain),
            }),
            Err(panic) => Err(BuiltinFailure {
                panic,
                owned: owned.retained(retain),
            }),
        };
        self.driver().observation_site(None);
        outcome
    }

    pub fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Heap::new(vec![inner]),
        }
    }

    pub fn builtin_none(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
    }

    fn builtin_inner(
        &mut self,
        kind: Builtin,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use Builtin as B;

        let plain = |value: Value| Ok((value, None));
        match kind {
            B::ListNew => plain(Value::List(WzList::new(Vec::new()))),
            B::MapNew => plain(Value::Map(Heap::new(WzMap::default()))),
            B::SetNew => plain(Value::Set(Heap::new(WzSet::default()))),
            B::DequeNew => plain(Value::Deque(Heap::new(VecDeque::new()))),
            B::Print => {
                let text = args.text(0);
                self.driver()
                    .stdout(&format!("{text}\n"))
                    .map_err(|error| {
                        self.panic_at(module, span, format!("stdout failed: {error}"))
                    })?;
                plain(Value::unit())
            }
            B::Panic => {
                let text = args.text(0);
                Err(self.panic_at(module, span, text.to_string()))
            }
            B::Sqrt => {
                let Value::Float(float) = args[0] else {
                    unreachable!("a checked Float argument")
                };
                let value = checked_float(float.sqrt()).map_err(|()| {
                    self.panic_at(
                        module,
                        span,
                        format!("sqrt has no real result for {float:?}"),
                    )
                })?;
                plain(Value::Float(value))
            }
            B::AbsInt => {
                let number = args[0].as_integer().expect("an integer argument");
                match number.checked_abs() {
                    Some(value) => plain(Value::integer(value)),
                    None => {
                        Err(self.panic_at(module, span, overflow_message(number.kind(), "`abs`")))
                    }
                }
            }
            B::AbsFloat => {
                let Value::Float(float) = args[0] else {
                    unreachable!("a checked Float argument")
                };
                plain(Value::Float(
                    checked_float(float.abs())
                        .expect("the absolute value of a finite Float is finite"),
                ))
            }
            B::MinInt | B::MaxInt => {
                let left = args[0].as_integer().expect("an integer argument");
                let right = args[1].as_integer().expect("an integer argument");
                let first = match left.compare(right) {
                    Ordering::Greater => kind == B::MaxInt,
                    Ordering::Less => kind == B::MinInt,
                    Ordering::Equal => true,
                };
                plain(Value::integer(if first { left } else { right }))
            }
            B::MinFloat | B::MaxFloat => {
                // Only a strict difference selects, so an equal first argument keeps zero's sign.
                let (Value::Float(left), Value::Float(right)) = (&args[0], &args[1]) else {
                    unreachable!("checked Float and Float arguments")
                };
                let value = match (kind, compare_values(self.world().desc, &args[0], &args[1])) {
                    (B::MinFloat, Ordering::Greater) | (B::MaxFloat, Ordering::Less) => *right,
                    _ => *left,
                };
                plain(Value::Float(
                    checked_float(value).expect("min and max return one finite operand"),
                ))
            }
            B::Convert { to, checked } => {
                let source = &args[0];
                let answer = match (to, source) {
                    (Target::Int(kind), Value::Float(float)) => {
                        FixedInt::from_float(kind, *float).map(Value::integer)
                    }
                    (Target::Int(kind), _) => source
                        .as_integer()
                        .expect("an integer source")
                        .convert(kind)
                        .map(Value::integer),
                    (Target::Float, Value::Raw(raw)) => raw.finite().map(Value::Float),
                    (Target::Float, _) => Some(Value::Float(
                        checked_float(source.as_integer().expect("an integer source").to_f64())
                            .expect("every integer converts to a finite Float"),
                    )),
                    (Target::Raw(kind), Value::Float(float)) => {
                        Some(Value::Raw(RawFloat::from_finite(kind, *float)))
                    }
                    (Target::Raw(kind), Value::Raw(raw)) => Some(Value::Raw(raw.convert(kind))),
                    (Target::Raw(_), _) => unreachable!("only a float converts into a raw float"),
                };
                match (answer, checked) {
                    (Some(value), false) => plain(value),
                    (Some(value), true) => plain(self.some_value(value)),
                    (None, true) => plain(self.builtin_none()),
                    (None, false) => {
                        let shown = match source {
                            Value::Float(float) => format!("Float value {float}"),
                            Value::Raw(raw) => format!("{} value {raw}", raw.kind().name()),
                            _ => {
                                let value = source.as_integer().expect("an integer source");
                                format!("{} value {value}", value.kind().name())
                            }
                        };
                        Err(self.panic_at(
                            module,
                            span,
                            format!("{shown} does not fit in {}", to.name()),
                        ))
                    }
                }
            }
            B::BitAnd | B::BitOr | B::BitXor => {
                let (Value::Int(left), Value::Int(right)) = (&args[0], &args[1]) else {
                    unreachable!("checked Int and Int arguments")
                };
                let value = match kind {
                    B::BitAnd => left & right,
                    B::BitOr => left | right,
                    B::BitXor => left ^ right,
                    _ => unreachable!("a bitwise builtin"),
                };
                plain(Value::Int(value))
            }
            B::BitNot => {
                let Value::Int(value) = args[0] else {
                    unreachable!("a checked Int argument")
                };
                plain(Value::Int(!value))
            }
            B::Shl | B::Shr => {
                let (Value::Int(value), Value::Int(count)) = (&args[0], &args[1]) else {
                    unreachable!("checked Int and Int arguments")
                };
                let shift = u32::try_from(*count)
                    .ok()
                    .filter(|count| *count < i64::BITS)
                    .ok_or_else(|| {
                        self.panic_at(
                            module,
                            span,
                            format!("shift count {count} is outside 0..63"),
                        )
                    })?;
                let shifted = if kind == B::Shl {
                    (*value as u64).wrapping_shl(shift) as i64
                } else {
                    *value >> shift
                };
                plain(Value::Int(shifted))
            }

            B::Integer(family, op) => {
                let left = args[0].as_integer().expect("an integer argument");
                let (right, count) = match op {
                    IntOp::Neg | IntOp::Abs => (None, None),
                    IntOp::Shl | IntOp::Shr => {
                        let Value::Int(count) = args[1] else {
                            unreachable!("a shift count is an Int")
                        };
                        (None, Some(count))
                    }
                    _ => (
                        Some(args[1].as_integer().expect("an integer argument")),
                        None,
                    ),
                };
                match op.apply(family, left, right, count) {
                    Ok(Some(value)) if family == Family::Checked => {
                        plain(self.some_value(Value::integer(value)))
                    }
                    Ok(Some(value)) => plain(Value::integer(value)),
                    Ok(None) => plain(self.builtin_none()),
                    Err(IntFault::DivideByZero) => {
                        Err(self.panic_at(module, span, "division by zero"))
                    }
                    Err(IntFault::Overflow) => {
                        unreachable!("only `/` can overflow, and it answers")
                    }
                }
            }
            B::ToBits => {
                let Value::Raw(raw) = args[0] else {
                    unreachable!("a checked Raw argument")
                };
                plain(Value::integer(raw.bits_value()))
            }
            B::FromBits => {
                let bits = args[0].as_integer().expect("an unsigned argument");
                let kind = if bits.kind() == IntKind::U32 {
                    FloatKind::F32
                } else {
                    FloatKind::F64
                };
                plain(Value::Raw(RawFloat::from_bits(kind, bits.bits() as u64)))
            }
            B::TotalKey => {
                let Value::Raw(raw) = args[0] else {
                    unreachable!("a checked Raw argument")
                };
                plain(Value::integer(raw.total_key()))
            }
            B::CountOnes => {
                let value = args[0].as_integer().expect("an integer argument");
                plain(Value::Int(i64::from(value.count_ones())))
            }
            B::CheckedAddFloat
            | B::CheckedSubFloat
            | B::CheckedMulFloat
            | B::CheckedDivFloat
            | B::CheckedRemFloat => {
                let (Value::Float(left), Value::Float(right)) = (&args[0], &args[1]) else {
                    unreachable!("checked Float and Float arguments")
                };
                let op = match kind {
                    B::CheckedAddFloat => BinOp::Add,
                    B::CheckedSubFloat => BinOp::Sub,
                    B::CheckedMulFloat => BinOp::Mul,
                    B::CheckedDivFloat => BinOp::Div,
                    _ => BinOp::Rem,
                };
                plain(self.checked_float_value(float_binary(op, *left, *right).ok()))
            }
            B::CheckedSqrt => {
                let Value::Float(float) = args[0] else {
                    unreachable!("a checked Float argument")
                };
                plain(self.checked_float_value(checked_float(float.sqrt()).ok()))
            }

            B::ListPush => {
                let element = args.pop().expect("an argument");
                let Value::List(mut items) = args.pop().expect("an argument") else {
                    unreachable!("a checked List argument")
                };
                items.push(element);
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListPop => {
                let Value::List(mut items) = args.pop().expect("an argument") else {
                    unreachable!("a checked List argument")
                };
                let popped = items.pop();
                let answer = match popped {
                    Some(value) => self.some_value(value),
                    None => self.builtin_none(),
                };
                Ok((answer, Some(Value::List(items))))
            }
            B::ListLen => {
                let Value::List(items) = &args[0] else {
                    unreachable!("a checked List argument")
                };
                plain(Value::Int(items.len() as i64))
            }
            B::ListContains => {
                let Value::List(items) = &args[0] else {
                    unreachable!("a checked List argument")
                };
                let found = items.iter().any(|value| values_equal(value, &args[1]));
                plain(Value::Bool(found))
            }
            B::ListSort => {
                let Value::List(mut items) = args.swap_remove(0) else {
                    unreachable!("a checked List argument")
                };
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListConcat => {
                let Value::List(right) = args.pop().expect("an argument") else {
                    unreachable!("a checked List argument")
                };
                let Value::List(left) = args.pop().expect("an argument") else {
                    unreachable!("a checked List argument")
                };
                plain(Value::List(left.concat(right)))
            }
            B::ListIndexOf => {
                let Value::List(items) = &args[0] else {
                    unreachable!("a checked List argument")
                };
                let found = items.iter().position(|value| values_equal(value, &args[1]));
                plain(self.checked_int(found.map(|index| index as i64)))
            }
            B::ListInsertionPoint => plain(self.list_insertion_point(args)),
            B::ListSorted => {
                let Value::List(mut items) = args.swap_remove(0) else {
                    unreachable!("a checked List argument")
                };
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                plain(Value::List(items))
            }
            B::ListMin | B::ListMax => plain(self.list_extreme(kind, args)),
            B::ListSwap => {
                let Value::Int(second) = args[2] else {
                    unreachable!("a checked Int argument")
                };
                let Value::Int(first) = args[1] else {
                    unreachable!("a checked Int argument")
                };
                let Value::List(items) = &args[0] else {
                    unreachable!("a checked List argument")
                };
                let len = items.len();
                let valid =
                    |number: i64| usize::try_from(number).ok().filter(|&number| number < len);
                match (valid(first), valid(second)) {
                    (Some(left), Some(right)) => {
                        let Value::List(items) = &mut args[0] else {
                            unreachable!("a checked List argument")
                        };
                        items.swap(left, right);
                        let Value::List(items) = args.swap_remove(0) else {
                            unreachable!("a checked List argument")
                        };
                        Ok((Value::unit(), Some(Value::List(items))))
                    }
                    _ => Err(self.panic_at(
                        module,
                        span,
                        format!("swap({first}, {second}) is out of bounds (length {len})"),
                    )),
                }
            }
            B::ListGet => {
                let Value::Int(index) = args[1] else {
                    unreachable!("a checked Int argument")
                };
                let Value::List(items) = &args[0] else {
                    unreachable!("a checked List argument")
                };
                let answer = usize::try_from(index)
                    .ok()
                    .and_then(|index| items.get(index).cloned());
                plain(match answer {
                    Some(value) => self.some_value(value),
                    None => self.builtin_none(),
                })
            }
            B::ListJoin => plain(joined_list(args)),

            B::MapLen => {
                let Value::Map(map) = &args[0] else {
                    unreachable!("a checked Map argument")
                };
                plain(Value::Int(map.len() as i64))
            }
            B::MapContainsKey => {
                let Value::Map(map) = &args[0] else {
                    unreachable!("a checked Map argument")
                };
                let key = MapKey::of(&args[1]).expect("key type survived checking");
                plain(Value::Bool(map.contains(&key)))
            }
            B::MapRemove => {
                let key = MapKey::of(&args[1]).expect("key type survived checking");
                let Value::Map(mut map) = args.swap_remove(0) else {
                    unreachable!("a checked Map argument")
                };
                let removed = map.make_mut().remove(&key);
                let answer = match removed {
                    Some(value) => self.some_value(value),
                    None => self.builtin_none(),
                };
                Ok((answer, Some(Value::Map(map))))
            }
            B::MapKeys => {
                let Value::Map(map) = &args[0] else {
                    unreachable!("a checked Map argument")
                };
                plain(Value::List(WzList::new(
                    map.iter().map(|(key, _)| key.to_value()).collect(),
                )))
            }
            B::MapValues => {
                let Value::Map(map) = &args[0] else {
                    unreachable!("a checked Map argument")
                };
                plain(Value::List(WzList::new(
                    map.iter().map(|(_, value)| value.clone()).collect(),
                )))
            }

            B::MapFirst => {
                let Value::Map(map) = &args[0] else {
                    unreachable!("a checked Map argument")
                };
                let found = map.iter().next().map(|(key, value)| {
                    Value::Tuple(Heap::new(vec![key.to_value(), value.clone()]))
                });
                plain(found.map_or_else(|| self.builtin_none(), |entry| self.some_value(entry)))
            }
            B::SetAdd => {
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                let Value::Set(mut set) = args.swap_remove(0) else {
                    unreachable!("a checked Set argument")
                };
                set.make_mut().insert(element);
                Ok((Value::unit(), Some(Value::Set(set))))
            }
            B::SetRemove => {
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                let Value::Set(mut set) = args.swap_remove(0) else {
                    unreachable!("a checked Set argument")
                };
                let removed = set.make_mut().remove(&element);
                Ok((Value::Bool(removed), Some(Value::Set(set))))
            }
            B::SetLen => {
                let Value::Set(set) = &args[0] else {
                    unreachable!("a checked Set argument")
                };
                plain(Value::Int(set.len() as i64))
            }
            B::SetContains => {
                let Value::Set(set) = &args[0] else {
                    unreachable!("a checked Set argument")
                };
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                plain(Value::Bool(set.contains(&element)))
            }
            B::SetUnion | B::SetIntersect | B::SetDifference => plain(set_algebra(kind, args)),

            B::DequePushFront | B::DequePushBack => {
                let element = args.pop().expect("an argument");
                let Value::Deque(mut deque) = args.pop().expect("an argument") else {
                    unreachable!("a checked Deque argument")
                };
                if kind == B::DequePushFront {
                    deque.make_mut().push_front(element);
                } else {
                    deque.make_mut().push_back(element);
                }
                Ok((Value::unit(), Some(Value::Deque(deque))))
            }
            B::DequePopFront | B::DequePopBack => {
                let Value::Deque(mut deque) = args.pop().expect("an argument") else {
                    unreachable!("a checked Deque argument")
                };
                let popped = if kind == B::DequePopFront {
                    deque.make_mut().pop_front()
                } else {
                    deque.make_mut().pop_back()
                };
                let answer =
                    popped.map_or_else(|| self.builtin_none(), |value| self.some_value(value));
                Ok((answer, Some(Value::Deque(deque))))
            }
            B::DequeFront | B::DequeBack => {
                let Value::Deque(deque) = &args[0] else {
                    unreachable!("a checked Deque argument")
                };
                let found = if kind == B::DequeFront {
                    deque.front()
                } else {
                    deque.back()
                };
                plain(
                    found
                        .cloned()
                        .map_or_else(|| self.builtin_none(), |value| self.some_value(value)),
                )
            }
            B::DequeLen => {
                let Value::Deque(deque) = &args[0] else {
                    unreachable!("a checked Deque argument")
                };
                plain(Value::Int(deque.len() as i64))
            }

            B::HeapNew => plain(Value::Heap(Heap::new(Vec::new()))),
            B::HeapPush => self.heap_push(args),
            B::HeapPop => self.heap_pop(args),
            B::HeapPeek => {
                let Value::Heap(items) = &args[0] else {
                    unreachable!("a checked Heap argument")
                };
                plain(
                    items
                        .first()
                        .cloned()
                        .map_or_else(|| self.builtin_none(), |value| self.some_value(value)),
                )
            }
            B::HeapLen => {
                let Value::Heap(items) = &args[0] else {
                    unreachable!("a checked Heap argument")
                };
                plain(Value::Int(items.len() as i64))
            }
            B::StrLen => {
                let Value::Str(text) = &args[0] else {
                    unreachable!("a checked Str argument")
                };
                plain(Value::Int(text.chars().count() as i64))
            }
            B::StrByteCount => {
                let text = args.text(0);
                plain(Value::Int(text.len() as i64))
            }
            B::StrSlice | B::StrByteSlice => {
                let (Value::Str(text), range) = (&args[0], &args[1]) else {
                    unreachable!("a checked Str argument")
                };
                let sliced = if kind == B::StrSlice {
                    slice_string(text, range, self.world().range)
                } else {
                    byte_slice_string(text, range, self.world().range)
                }
                .map_err(|message| self.panic_at(module, span, message))?;
                plain(sliced)
            }
            B::StrChars => {
                let text = args.text(0);
                plain(Value::List(WzList::new(
                    text.chars().map(Value::character).collect(),
                )))
            }
            B::StrCodePoint => self.str_code_point(args, module, span),
            B::IntCharacter => {
                let number = args.int(0);
                let found = u32::try_from(number).ok().and_then(char::from_u32);
                plain(self.option_value(found.map(Value::character)))
            }
            B::StrRepeat => self.str_repeat(args, module, span),
            B::StrIsAsciiDigit
            | B::StrIsAsciiAlpha
            | B::StrIsAsciiAlphanumeric
            | B::StrIsAsciiSpace => plain(ascii_class(kind, args)),
            B::StrLines => {
                let text = args.text(0);
                plain(Value::List(WzList::new(
                    text.lines().map(Value::str).collect(),
                )))
            }
            B::StrSplit => {
                let text = args.text(0);
                let separator = args.text(1);
                if separator.is_empty() {
                    return Err(self.panic_at(module, span, "split separator must not be empty"));
                }
                plain(Value::List(WzList::new(
                    text.split(separator.as_ref()).map(Value::str).collect(),
                )))
            }
            B::StrTrim => {
                let text = args.text(0);
                plain(Value::str(text.trim()))
            }
            B::StrContains => {
                let text = args.text(0);
                let needle = args.text(1);
                plain(Value::Bool(text.contains(needle.as_ref())))
            }
            B::StrStartsWith => {
                let text = args.text(0);
                let affix = args.text(1);
                plain(Value::Bool(text.starts_with(affix.as_ref())))
            }
            B::StrEndsWith => {
                let text = args.text(0);
                let affix = args.text(1);
                plain(Value::Bool(text.ends_with(affix.as_ref())))
            }
            B::StrReplace => {
                let text = args.text(0);
                let from = args.text(1);
                let to = args.text(2);
                plain(Value::str(text.replace(from.as_ref(), to.as_ref())))
            }
            B::StrToUpper => {
                let text = args.text(0);
                plain(Value::str(text.to_uppercase()))
            }
            B::StrToLower => {
                let text = args.text(0);
                plain(Value::str(text.to_lowercase()))
            }
            B::StrParseInt => {
                let text = args.text(0);
                plain(match text.parse::<i64>() {
                    Ok(number) => self.ok_value(Value::Int(number)),
                    Err(_) => self.err_value(self.parse_error(text)),
                })
            }
            B::StrParseFloat => {
                let text = args.text(0);
                plain(
                    match text
                        .parse::<f64>()
                        .ok()
                        .and_then(|float| checked_float(float).ok())
                    {
                        Some(float) => self.ok_value(Value::Float(float)),
                        None => self.err_value(self.parse_error(text)),
                    },
                )
            }

            B::BytesNew
            | B::BytesLen
            | B::BytesGet
            | B::BytesPush
            | B::BytesConcat
            | B::ListToBytes
            | B::BytesNumber(..)
            | B::StrEncodeUtf8
            | B::BytesDecodeUtf8
            | B::FsReadBytes
            | B::FsWriteBytes => self.bytes_builtin(kind, args, module, span),

            B::OptUnwrap => {
                if args.variant(0) == 0 {
                    plain(take_payload(args))
                } else {
                    Err(self.panic_at(module, span, "unwrap on None"))
                }
            }
            B::OptUnwrapOr | B::ResUnwrapOr => {
                if args.variant(0) == 0 {
                    plain(take_payload(args))
                } else {
                    plain(args.pop().expect("fallback argument"))
                }
            }
            B::OptIsSome | B::OptIsNone => {
                let variant = args.variant(0);
                let is_some = variant == 0;
                plain(Value::Bool(if kind == B::OptIsSome {
                    is_some
                } else {
                    !is_some
                }))
            }
            B::ResUnwrap => {
                if args.variant(0) == 0 {
                    plain(take_payload(args))
                } else {
                    let Value::Enum { payload, .. } = &args[0] else {
                        unreachable!("a checked enum argument")
                    };
                    let shown = render_debug(&payload[0], self.world());
                    Err(self.panic_at(module, span, format!("unwrap on Err({shown})")))
                }
            }
            B::ResIsOk | B::ResIsErr => {
                let variant = args.variant(0);
                let is_ok = variant == 0;
                plain(Value::Bool(if kind == B::ResIsOk { is_ok } else { !is_ok }))
            }

            B::FsReadText => {
                let path = args.text(0);
                plain(match self.driver().fs_read_text(path.as_ref()) {
                    Ok(text) => self.ok_value(Value::str(text)),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::FsWriteText => {
                let path = args.text(0);
                let text = args.text(1);
                plain(
                    match self.driver().fs_write_text(path.as_ref(), text.as_ref()) {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(error) => self.err_value(self.fs_error(&error, path)),
                    },
                )
            }
            B::FsExists => {
                let path = args.text(0);
                plain(Value::Bool(self.driver().fs_exists(path.as_ref())))
            }
            B::FsListDir => {
                let path = args.text(0);
                plain(match self.driver().fs_list_dir(path.as_ref()) {
                    Ok(names) => self.ok_value(Value::List(WzList::new(
                        names.into_iter().map(Value::str).collect(),
                    ))),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::EnvArgs => {
                let args = self.driver().args().to_vec();
                plain(Value::List(WzList::new(
                    args.iter().map(Value::str).collect(),
                )))
            }
            B::EnvVar => {
                let name = args.text(0);
                let value = self.driver().env_var(name.as_ref());
                plain(self.option_value(value.map(Value::str)))
            }
            B::TimeNowMs => plain(Value::Int(self.driver().now_ms())),
            B::TimeSleepMs => {
                let millis = args.int(0);
                if millis < 0 {
                    return Err(self.panic_at(module, span, "sleep_ms needs a duration >= 0"));
                }
                self.driver().sleep_ms(millis as u64);
                plain(Value::unit())
            }
            B::RandomInt => self.random_int(args, module, span),
            // Only the VM can park the caller.
            B::TaskJoin | B::ChanNew | B::ChanSend | B::ChanReceive | B::ChanClose => {
                Err(self.panic_at(module, span, crate::interp::VM_ONLY))
            }
            B::RandomFloat => {
                // 53 bits of mantissa, the widest draw that stays exact in f64.
                let bits = self.driver().entropy() >> 11;
                plain(Value::Float(
                    checked_float(bits as f64 / (1u64 << 53) as f64)
                        .expect("random.float constructs a value in [0, 1)"),
                ))
            }
            B::IoReadLine => match self.driver().read_line() {
                Ok(None) => plain(self.builtin_none()),
                Ok(Some(line)) => plain(self.some_value(Value::str(line))),
                Err(error) => Err(self.panic_at(module, span, format!("stdin failed: {error}"))),
            },
            B::IoEprint => {
                let text = args.text(0);
                self.driver().stderr(text).map_err(|error| {
                    self.panic_at(module, span, format!("stderr failed: {error}"))
                })?;
                plain(Value::unit())
            }
            B::Exit => self.exit(args, module, span),
        }
    }

    fn panic_at(&self, module: ModuleId, span: Span, message: impl Into<String>) -> Box<Panic> {
        self.raise(module, span, message.into())
    }

    fn checked_float_value(&self, answer: Option<f64>) -> Value {
        match answer {
            Some(value) => self.some_value(Value::Float(value)),
            None => self.builtin_none(),
        }
    }

    fn checked_int(&self, answer: Option<i64>) -> Value {
        match answer {
            Some(value) => self.some_value(Value::Int(value)),
            None => self.builtin_none(),
        }
    }

    fn list_insertion_point(&self, args: &BuiltinArgs) -> Value {
        let items = args.list(0);
        let desc = self.world().desc;
        let (mut low, mut high) = (0usize, items.len());
        while low < high {
            let mid = low + (high - low) / 2;
            if compare_values(desc, &items[mid], &args[1]) == Ordering::Less {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Value::Int(low as i64)
    }

    fn list_extreme(&self, kind: Builtin, args: &BuiltinArgs) -> Value {
        let items = args.list(0);
        let desc = self.world().desc;
        let wanted = if kind == Builtin::ListMin {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        // Ties keep the earliest element, as two-argument `min` and `max` do.
        let found = items.iter().fold(None::<&Value>, |best, item| match best {
            Some(best) if compare_values(desc, item, best) != wanted => Some(best),
            _ => Some(item),
        });
        self.option_value(found.cloned())
    }

    fn heap_push(&self, args: &mut BuiltinArgs) -> RawOutcome {
        let value = args.pop().expect("an argument");
        let Value::Heap(mut items) = args.pop().expect("an argument") else {
            unreachable!("a checked Heap argument")
        };
        let desc = self.world().desc;
        let heap = items.make_mut();
        heap.push(value);
        let mut index = heap.len() - 1;
        while index > 0 {
            let parent = (index - 1) / 2;
            if compare_values(desc, &heap[index], &heap[parent]) != Ordering::Less {
                break;
            }
            heap.swap(index, parent);
            index = parent;
        }
        Ok((Value::unit(), Some(Value::Heap(items))))
    }

    fn heap_pop(&self, args: &mut BuiltinArgs) -> RawOutcome {
        let Value::Heap(mut items) = args.pop().expect("an argument") else {
            unreachable!("a checked Heap argument")
        };
        let desc = self.world().desc;
        let heap = items.make_mut();
        let smallest = if heap.is_empty() {
            None
        } else {
            let last = heap.len() - 1;
            heap.swap(0, last);
            let taken = heap.pop();
            sift_down(heap, desc);
            taken
        };
        Ok((self.option_value(smallest), Some(Value::Heap(items))))
    }

    fn str_code_point(&self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let text = args.text(0);
        let mut chars = text.chars();
        let (Some(character), None) = (chars.next(), chars.next()) else {
            return Err(self.panic_at(
                module,
                span,
                format!(
                    "code_point expects one character, found {}",
                    text.chars().count()
                ),
            ));
        };
        Ok((Value::Int(i64::from(character as u32)), None))
    }

    fn option_value(&self, value: Option<Value>) -> Value {
        match value {
            Some(value) => self.some_value(value),
            None => self.builtin_none(),
        }
    }

    fn str_repeat(&self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let text = args.text(0);
        let count = args.int(1);
        if count < 0 {
            return Err(self.panic_at(module, span, format!("repeat count {count} is negative")));
        }
        let times = usize::try_from(count)
            .map_err(|_| self.panic_at(module, span, "repeat result is too large"))?;
        let repeated =
            repeat_text(text, times).map_err(|message| self.panic_at(module, span, message))?;
        Ok((Value::str(repeated), None))
    }

    fn ok_value(&self, value: Value) -> Value {
        Value::Enum {
            id: self.world().result,
            variant: 0,
            payload: Heap::new(vec![value]),
        }
    }

    fn err_value(&self, error: Value) -> Value {
        Value::Enum {
            id: self.world().result,
            variant: 1,
            payload: Heap::new(vec![error]),
        }
    }

    fn parse_error(&self, text: &str) -> Value {
        Value::Enum {
            id: self.world().parse_error,
            variant: 0,
            payload: Heap::new(vec![Value::str(text)]),
        }
    }

    fn fs_error(&self, error: &std::io::Error, path: &str) -> Value {
        let (variant, detail) = match error.kind() {
            std::io::ErrorKind::NotFound => (0, path.to_string()),
            std::io::ErrorKind::PermissionDenied => (1, path.to_string()),
            _ => (2, format!("{path}: {error}")),
        };
        Value::Enum {
            id: self.world().fs_error,
            variant,
            payload: Heap::new(vec![Value::str(detail)]),
        }
    }

    fn random_int(&mut self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let low = args.int(0);
        let high = args.int(1);
        if low > high {
            return Err(self.panic_at(
                module,
                span,
                format!("random.int needs low <= high, got {low} and {high}"),
            ));
        }
        let span_len = (high as i128 - low as i128 + 1) as u128;
        let draw = (self.driver().entropy() as u128) % span_len;
        Ok((Value::Int((low as i128 + draw as i128) as i64), None))
    }

    fn exit(&mut self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let code = args.int(0);
        let code = u8::try_from(code)
            .map_err(|_| self.panic_at(module, span, format!("invalid exit code {code}")))?;
        self.driver().request_exit(code);
        let mut reason = self.panic_at(module, span, format!("exit({code})"));
        reason.cause = crate::execution::FailureCause::Termination(code);
        Err(reason)
    }
}

fn joined_list(args: &BuiltinArgs) -> Value {
    let items = args.list(0);
    let separator = args.text(1);
    let parts: Vec<&str> = items
        .iter()
        .map(|value| match value {
            Value::Str(text) => text.as_ref(),
            _ => unreachable!("join element type survived checking"),
        })
        .collect();
    Value::str(parts.join(separator.as_ref()))
}

fn set_algebra(kind: Builtin, args: &BuiltinArgs) -> Value {
    let (Value::Set(left), Value::Set(right)) = (&args[0], &args[1]) else {
        unreachable!("checked Set and Set arguments")
    };
    let mut members = WzSet::default();
    match kind {
        Builtin::SetUnion => {
            for element in left.iter().chain(right.iter()) {
                members.insert(element.clone());
            }
        }
        Builtin::SetIntersect => {
            for element in left.iter().filter(|element| right.contains(element)) {
                members.insert(element.clone());
            }
        }
        Builtin::SetDifference => {
            for element in left.iter().filter(|element| !right.contains(element)) {
                members.insert(element.clone());
            }
        }
        _ => unreachable!("only set algebra reaches set_algebra"),
    }
    Value::Set(Heap::new(members))
}

// Non-empty and every character, so no predicate has to panic.
fn ascii_class(kind: Builtin, args: &BuiltinArgs) -> Value {
    let text = args.text(0);
    let holds = |character: char| match kind {
        Builtin::StrIsAsciiDigit => character.is_ascii_digit(),
        Builtin::StrIsAsciiAlpha => character.is_ascii_alphabetic(),
        Builtin::StrIsAsciiAlphanumeric => character.is_ascii_alphanumeric(),
        _ => character == ' ' || character == '\t' || character == '\n' || character == '\r',
    };
    Value::Bool(!text.is_empty() && text.chars().all(holds))
}

fn take_payload(args: &mut BuiltinArgs) -> Value {
    let Value::Enum { mut payload, .. } = args.swap_remove(0) else {
        unreachable!("a checked enum argument")
    };
    std::mem::replace(&mut payload.make_mut()[0], Value::unit())
}

fn sift_down(heap: &mut [Value], desc: crate::check::types::EnumId) {
    let mut index = 0;
    loop {
        let (left, right) = (2 * index + 1, 2 * index + 2);
        let mut least = index;
        for child in [left, right] {
            if child < heap.len()
                && compare_values(desc, &heap[child], &heap[least]) == Ordering::Less
            {
                least = child;
            }
        }
        if least == index {
            break;
        }
        heap.swap(index, least);
        index = least;
    }
}

#[cfg(test)]
mod tests;
