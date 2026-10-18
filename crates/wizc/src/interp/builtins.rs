//! The prelude and `std` primitives, shared by every backend.
//!
//! A builtin talks to its host through [`Host`] rather than to one evaluator,
//! so the tree-walker and the bytecode VM run byte-for-byte the same `print`,
//! the same `parse_int`, and the same collection operations.

use crate::ast::BinOp;
use crate::check::types::ModuleId;
use crate::check::world::{Builtin, World};
use crate::interp::Panic;
use crate::interp::value::{
    Heap, MapKey, Value, WzList, byte_slice_string, checked_float, compare_values, float_binary,
    render_debug, slice_string,
};
use crate::numeric::{
    Family, FixedInt, FloatKind, IntFault, IntKind, IntOp, RawFloat, Target, overflow_message,
};
use crate::span::Span;

mod bytes;

/// What a builtin needs from whichever machine is running it.
pub trait Host {
    fn world(&self) -> &World;
    fn driver(&mut self) -> &mut dyn crate::runtime::RuntimeDriver;
    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic>;
}

pub struct BuiltinFailure {
    pub panic: Box<Panic>,
    pub owned: Vec<OwnedValue>,
}

pub struct BuiltinSuccess {
    pub value: Value,
    pub writeback: Option<Value>,
    pub owned: Vec<OwnedValue>,
}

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

pub type Outcome = Result<BuiltinSuccess, BuiltinFailure>;
type RawOutcome = Result<(Value, Option<Value>), Box<Panic>>;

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
    fn panic_at(&self, module: ModuleId, span: Span, message: impl Into<String>) -> Box<Panic> {
        self.raise(module, span, message.into())
    }

    /// Runs one builtin. Returns the result plus, for inout builtins, the new
    /// value of the first argument (written back to the caller's place).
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
            B::MapNew => plain(Value::Map(
                Heap::new(crate::interp::value::WzMap::default()),
            )),
            B::SetNew => plain(Value::Set(
                Heap::new(crate::interp::value::WzSet::default()),
            )),
            B::DequeNew => plain(Value::Deque(Heap::new(std::collections::VecDeque::new()))),
            B::Print => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                self.driver()
                    .stdout(&format!("{s}\n"))
                    .map_err(|e| self.panic_at(module, span, format!("stdout failed: {e}")))?;
                plain(Value::unit())
            }
            B::Panic => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                Err(self.panic_at(module, span, s.to_string()))
            }
            B::Sqrt => {
                let Value::Float(f) = args[0] else {
                    unreachable!()
                };
                let value = checked_float(f.sqrt()).map_err(|()| {
                    self.panic_at(module, span, format!("sqrt has no real result for {f:?}"))
                })?;
                plain(Value::Float(value))
            }
            B::AbsInt => {
                let n = args[0].as_integer().expect("an integer argument");
                match n.checked_abs() {
                    Some(v) => plain(Value::integer(v)),
                    None => Err(self.panic_at(module, span, overflow_message(n.kind(), "`abs`"))),
                }
            }
            B::AbsFloat => {
                let Value::Float(f) = args[0] else {
                    unreachable!()
                };
                plain(Value::Float(
                    checked_float(f.abs()).expect("the absolute value of a finite Float is finite"),
                ))
            }
            B::MinInt | B::MaxInt => {
                let a = args[0].as_integer().expect("an integer argument");
                let b = args[1].as_integer().expect("an integer argument");
                let first = match a.compare(b) {
                    std::cmp::Ordering::Greater => kind == B::MaxInt,
                    std::cmp::Ordering::Less => kind == B::MinInt,
                    std::cmp::Ordering::Equal => true,
                };
                plain(Value::integer(if first { a } else { b }))
            }
            B::MinFloat | B::MaxFloat => {
                // Select only on a strict difference, so an equal first
                // argument keeps its representation, including zero's sign.
                let (Value::Float(a), Value::Float(b)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let v = match (kind, compare_values(self.world().desc, &args[0], &args[1])) {
                    (B::MinFloat, std::cmp::Ordering::Greater)
                    | (B::MaxFloat, std::cmp::Ordering::Less) => *b,
                    _ => *a,
                };
                plain(Value::Float(
                    checked_float(v).expect("min and max return one finite operand"),
                ))
            }
            B::Convert { to, checked } => {
                let source = &args[0];
                let answer = match (to, source) {
                    (Target::Int(kind), Value::Float(f)) => {
                        FixedInt::from_float(kind, *f).map(Value::integer)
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
                    (Target::Raw(kind), Value::Float(f)) => {
                        Some(Value::Raw(RawFloat::from_finite(kind, *f)))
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
                            Value::Float(f) => format!("Float value {f}"),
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
                    unreachable!()
                };
                let value = match kind {
                    B::BitAnd => left & right,
                    B::BitOr => left | right,
                    B::BitXor => left ^ right,
                    _ => unreachable!(),
                };
                plain(Value::Int(value))
            }
            B::BitNot => {
                let Value::Int(value) = args[0] else {
                    unreachable!()
                };
                plain(Value::Int(!value))
            }
            B::Shl | B::Shr => {
                let (Value::Int(value), Value::Int(count)) = (&args[0], &args[1]) else {
                    unreachable!()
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
                    unreachable!()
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
                    unreachable!()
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
                let (Value::Float(a), Value::Float(b)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let op = match kind {
                    B::CheckedAddFloat => BinOp::Add,
                    B::CheckedSubFloat => BinOp::Sub,
                    B::CheckedMulFloat => BinOp::Mul,
                    B::CheckedDivFloat => BinOp::Div,
                    _ => BinOp::Rem,
                };
                plain(self.checked_float_value(float_binary(op, *a, *b).ok()))
            }
            B::CheckedSqrt => {
                let Value::Float(f) = args[0] else {
                    unreachable!()
                };
                plain(self.checked_float_value(checked_float(f.sqrt()).ok()))
            }

            B::ListPush => {
                let x = args.pop().expect("arg");
                let Value::List(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                items.push(x);
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListPop => {
                let Value::List(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let popped = items.pop();
                let result = match popped {
                    Some(v) => self.some_value(v),
                    None => self.builtin_none(),
                };
                Ok((result, Some(Value::List(items))))
            }
            B::ListLen => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(items.len() as i64))
            }
            B::ListContains => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let found = items
                    .iter()
                    .any(|v| crate::interp::value::values_equal(v, &args[1]));
                plain(Value::Bool(found))
            }
            B::ListSort => {
                let Value::List(mut items) = args.swap_remove(0) else {
                    unreachable!()
                };
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListConcat => {
                let Value::List(right) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let Value::List(left) = args.pop().expect("arg") else {
                    unreachable!()
                };
                plain(Value::List(left.concat(right)))
            }
            B::ListIndexOf => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let found = items
                    .iter()
                    .position(|v| crate::interp::value::values_equal(v, &args[1]));
                plain(self.checked_int(found.map(|at| at as i64)))
            }
            B::ListInsertionPoint => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let desc = self.world().desc;
                let (mut low, mut high) = (0usize, items.len());
                while low < high {
                    let mid = low + (high - low) / 2;
                    if compare_values(desc, &items[mid], &args[1]) == std::cmp::Ordering::Less {
                        low = mid + 1;
                    } else {
                        high = mid;
                    }
                }
                plain(Value::Int(low as i64))
            }
            B::ListSorted => {
                let Value::List(mut items) = args.swap_remove(0) else {
                    unreachable!()
                };
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                plain(Value::List(items))
            }
            B::ListMin | B::ListMax => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let desc = self.world().desc;
                let wanted = if kind == B::ListMin {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
                // Ties keep the earliest element, which is what `min` and
                // `max` on two arguments already do.
                let found = items.iter().fold(None::<&Value>, |best, item| match best {
                    Some(best) if compare_values(desc, item, best) != wanted => Some(best),
                    _ => Some(item),
                });
                plain(
                    found
                        .cloned()
                        .map_or_else(|| self.builtin_none(), |value| self.some_value(value)),
                )
            }
            B::ListSwap => {
                let Value::Int(j) = args[2] else {
                    unreachable!()
                };
                let Value::Int(i) = args[1] else {
                    unreachable!()
                };
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let len = items.len();
                let valid = |n: i64| usize::try_from(n).ok().filter(|&n| n < len);
                match (valid(i), valid(j)) {
                    (Some(a), Some(b)) => {
                        let Value::List(items) = &mut args[0] else {
                            unreachable!()
                        };
                        items.swap(a, b);
                        let Value::List(items) = args.swap_remove(0) else {
                            unreachable!()
                        };
                        Ok((Value::unit(), Some(Value::List(items))))
                    }
                    _ => Err(self.panic_at(
                        module,
                        span,
                        format!("swap({i}, {j}) is out of bounds (length {len})"),
                    )),
                }
            }
            B::ListGet => {
                let Value::Int(i) = args[1] else {
                    unreachable!()
                };
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let result = usize::try_from(i).ok().and_then(|i| items.get(i).cloned());
                plain(match result {
                    Some(v) => self.some_value(v),
                    None => self.builtin_none(),
                })
            }
            B::ListJoin => {
                let (Value::List(items), Value::Str(sep)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let parts: Vec<&str> = items
                    .iter()
                    .map(|v| match v {
                        Value::Str(s) => s.as_ref(),
                        _ => unreachable!("join element type survived checking"),
                    })
                    .collect();
                plain(Value::str(parts.join(sep.as_ref())))
            }

            B::MapLen => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(map.len() as i64))
            }
            B::MapContainsKey => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                let key = MapKey::of(&args[1]).expect("key type survived checking");
                plain(Value::Bool(map.contains(&key)))
            }
            B::MapRemove => {
                let key = MapKey::of(&args[1]).expect("key type survived checking");
                let Value::Map(mut map) = args.swap_remove(0) else {
                    unreachable!()
                };
                let removed = map.make_mut().remove(&key);
                let result = match removed {
                    Some(v) => self.some_value(v),
                    None => self.builtin_none(),
                };
                Ok((result, Some(Value::Map(map))))
            }
            B::MapKeys => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(WzList::new(
                    map.iter().map(|(k, _)| k.to_value()).collect(),
                )))
            }
            B::MapValues => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(WzList::new(
                    map.iter().map(|(_, v)| v.clone()).collect(),
                )))
            }

            B::MapFirst => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                let found = map.iter().next().map(|(key, value)| {
                    Value::Tuple(Heap::new(vec![key.to_value(), value.clone()]))
                });
                plain(found.map_or_else(|| self.builtin_none(), |entry| self.some_value(entry)))
            }
            B::SetAdd => {
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                let Value::Set(mut set) = args.swap_remove(0) else {
                    unreachable!()
                };
                set.make_mut().insert(element);
                Ok((Value::unit(), Some(Value::Set(set))))
            }
            B::SetRemove => {
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                let Value::Set(mut set) = args.swap_remove(0) else {
                    unreachable!()
                };
                let removed = set.make_mut().remove(&element);
                Ok((Value::Bool(removed), Some(Value::Set(set))))
            }
            B::SetLen => {
                let Value::Set(set) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(set.len() as i64))
            }
            B::SetContains => {
                let Value::Set(set) = &args[0] else {
                    unreachable!()
                };
                let element = MapKey::of(&args[1]).expect("set element type survived checking");
                plain(Value::Bool(set.contains(&element)))
            }
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                let (Value::Set(left), Value::Set(right)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let mut result = crate::interp::value::WzSet::default();
                match kind {
                    B::SetUnion => {
                        for element in left.iter().chain(right.iter()) {
                            result.insert(element.clone());
                        }
                    }
                    B::SetIntersect => {
                        for element in left.iter().filter(|element| right.contains(element)) {
                            result.insert(element.clone());
                        }
                    }
                    B::SetDifference => {
                        for element in left.iter().filter(|element| !right.contains(element)) {
                            result.insert(element.clone());
                        }
                    }
                    _ => unreachable!(),
                }
                plain(Value::Set(Heap::new(result)))
            }

            B::DequePushFront | B::DequePushBack => {
                let element = args.pop().expect("arg");
                let Value::Deque(mut deque) = args.pop().expect("arg") else {
                    unreachable!()
                };
                if kind == B::DequePushFront {
                    deque.make_mut().push_front(element);
                } else {
                    deque.make_mut().push_back(element);
                }
                Ok((Value::unit(), Some(Value::Deque(deque))))
            }
            B::DequePopFront | B::DequePopBack => {
                let Value::Deque(mut deque) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let popped = if kind == B::DequePopFront {
                    deque.make_mut().pop_front()
                } else {
                    deque.make_mut().pop_back()
                };
                let result = popped.map_or_else(|| self.builtin_none(), |v| self.some_value(v));
                Ok((result, Some(Value::Deque(deque))))
            }
            B::DequeFront | B::DequeBack => {
                let Value::Deque(deque) = &args[0] else {
                    unreachable!()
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
                    unreachable!()
                };
                plain(Value::Int(deque.len() as i64))
            }

            B::HeapNew => plain(Value::Heap(Heap::new(Vec::new()))),
            B::HeapPush => {
                let value = args.pop().expect("arg");
                let Value::Heap(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let desc = self.world().desc;
                let heap = items.make_mut();
                heap.push(value);
                let mut at = heap.len() - 1;
                while at > 0 {
                    let parent = (at - 1) / 2;
                    if compare_values(desc, &heap[at], &heap[parent]) != std::cmp::Ordering::Less {
                        break;
                    }
                    heap.swap(at, parent);
                    at = parent;
                }
                Ok((Value::unit(), Some(Value::Heap(items))))
            }
            B::HeapPop => {
                let Value::Heap(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let desc = self.world().desc;
                let heap = items.make_mut();
                let smallest = if heap.is_empty() {
                    None
                } else {
                    let last = heap.len() - 1;
                    heap.swap(0, last);
                    let taken = heap.pop();
                    let mut at = 0;
                    loop {
                        let (left, right) = (2 * at + 1, 2 * at + 2);
                        let mut least = at;
                        for child in [left, right] {
                            if child < heap.len()
                                && compare_values(desc, &heap[child], &heap[least])
                                    == std::cmp::Ordering::Less
                            {
                                least = child;
                            }
                        }
                        if least == at {
                            break;
                        }
                        heap.swap(at, least);
                        at = least;
                    }
                    taken
                };
                let result = match smallest {
                    Some(value) => self.some_value(value),
                    None => self.builtin_none(),
                };
                Ok((result, Some(Value::Heap(items))))
            }
            B::HeapPeek => {
                let Value::Heap(items) = &args[0] else {
                    unreachable!()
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
                    unreachable!()
                };
                plain(Value::Int(items.len() as i64))
            }
            B::StrLen => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(s.chars().count() as i64))
            }
            B::StrByteCount => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(s.len() as i64))
            }
            B::StrSlice | B::StrByteSlice => {
                let (Value::Str(text), range) = (&args[0], &args[1]) else {
                    unreachable!()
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
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(WzList::new(
                    s.chars().map(Value::character).collect(),
                )))
            }
            B::StrCodePoint => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                let mut chars = s.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!(
                            "code_point expects one character, found {}",
                            s.chars().count()
                        ),
                    ));
                };
                plain(Value::Int(i64::from(c as u32)))
            }
            B::IntCharacter => {
                let Value::Int(n) = args[0] else {
                    unreachable!()
                };
                let found = u32::try_from(n).ok().and_then(char::from_u32);
                plain(match found {
                    Some(c) => self.some_value(Value::character(c)),
                    None => self.builtin_none(),
                })
            }
            B::StrRepeat => {
                let (Value::Str(s), Value::Int(count)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                if *count < 0 {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("repeat count {count} is negative"),
                    ));
                }
                let times = usize::try_from(*count)
                    .map_err(|_| self.panic_at(module, span, "repeat result is too large"))?;
                let repeated = super::value::repeat_text(s, times)
                    .map_err(|message| self.panic_at(module, span, message))?;
                plain(Value::str(repeated))
            }
            B::StrIsAsciiDigit
            | B::StrIsAsciiAlpha
            | B::StrIsAsciiAlphanumeric
            | B::StrIsAsciiSpace => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                // Non-empty and every character, which is `str.isdigit()`'s
                // shape: total, so no predicate has to panic.
                let holds = |c: char| match kind {
                    B::StrIsAsciiDigit => c.is_ascii_digit(),
                    B::StrIsAsciiAlpha => c.is_ascii_alphabetic(),
                    B::StrIsAsciiAlphanumeric => c.is_ascii_alphanumeric(),
                    _ => c == ' ' || c == '\t' || c == '\n' || c == '\r',
                };
                plain(Value::Bool(!s.is_empty() && s.chars().all(holds)))
            }
            B::StrLines => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(WzList::new(
                    s.lines().map(Value::str).collect(),
                )))
            }
            B::StrSplit => {
                let (Value::Str(s), Value::Str(sep)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                if sep.is_empty() {
                    return Err(self.panic_at(module, span, "split separator must not be empty"));
                }
                plain(Value::List(WzList::new(
                    s.split(sep.as_ref()).map(Value::str).collect(),
                )))
            }
            B::StrTrim => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::str(s.trim()))
            }
            B::StrContains => {
                let (Value::Str(s), Value::Str(sub)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(Value::Bool(s.contains(sub.as_ref())))
            }
            B::StrStartsWith => {
                let (Value::Str(s), Value::Str(p)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(Value::Bool(s.starts_with(p.as_ref())))
            }
            B::StrEndsWith => {
                let (Value::Str(s), Value::Str(p)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(Value::Bool(s.ends_with(p.as_ref())))
            }
            B::StrReplace => {
                let (Value::Str(s), Value::Str(from), Value::Str(to)) =
                    (&args[0], &args[1], &args[2])
                else {
                    unreachable!()
                };
                plain(Value::str(s.replace(from.as_ref(), to.as_ref())))
            }
            B::StrToUpper => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::str(s.to_uppercase()))
            }
            B::StrToLower => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::str(s.to_lowercase()))
            }
            B::StrParseInt => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(match s.parse::<i64>() {
                    Ok(n) => self.ok_value(Value::Int(n)),
                    Err(_) => self.err_value(self.parse_error(s)),
                })
            }
            B::StrParseFloat => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(
                    match s.parse::<f64>().ok().and_then(|f| checked_float(f).ok()) {
                        Some(f) => self.ok_value(Value::Float(f)),
                        None => self.err_value(self.parse_error(s)),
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
                let Value::Enum { variant, .. } = &args[0] else {
                    unreachable!()
                };
                if *variant == 0 {
                    let Value::Enum { mut payload, .. } = args.swap_remove(0) else {
                        unreachable!()
                    };
                    let value = std::mem::replace(&mut payload.make_mut()[0], Value::unit());
                    plain(value)
                } else {
                    Err(self.panic_at(module, span, "unwrap on None"))
                }
            }
            B::OptUnwrapOr => {
                let Value::Enum { variant, .. } = &args[0] else {
                    unreachable!()
                };
                if *variant == 0 {
                    let Value::Enum { mut payload, .. } = args.swap_remove(0) else {
                        unreachable!()
                    };
                    let value = std::mem::replace(&mut payload.make_mut()[0], Value::unit());
                    plain(value)
                } else {
                    plain(args.pop().expect("fallback argument"))
                }
            }
            B::OptIsSome | B::OptIsNone => {
                let Value::Enum { variant, .. } = &args[0] else {
                    unreachable!()
                };
                let is_some = *variant == 0;
                plain(Value::Bool(if kind == B::OptIsSome {
                    is_some
                } else {
                    !is_some
                }))
            }
            B::ResUnwrap => {
                let Value::Enum {
                    variant, payload, ..
                } = &args[0]
                else {
                    unreachable!()
                };
                if *variant == 0 {
                    let Value::Enum { mut payload, .. } = args.swap_remove(0) else {
                        unreachable!()
                    };
                    let value = std::mem::replace(&mut payload.make_mut()[0], Value::unit());
                    plain(value)
                } else {
                    let shown = render_debug(&payload[0], self.world());
                    Err(self.panic_at(module, span, format!("unwrap on Err({shown})")))
                }
            }
            B::ResUnwrapOr => {
                let Value::Enum { variant, .. } = &args[0] else {
                    unreachable!()
                };
                if *variant == 0 {
                    let Value::Enum { mut payload, .. } = args.swap_remove(0) else {
                        unreachable!()
                    };
                    let value = std::mem::replace(&mut payload.make_mut()[0], Value::unit());
                    plain(value)
                } else {
                    plain(args.pop().expect("fallback argument"))
                }
            }
            B::ResIsOk | B::ResIsErr => {
                let Value::Enum { variant, .. } = &args[0] else {
                    unreachable!()
                };
                let is_ok = *variant == 0;
                plain(Value::Bool(if kind == B::ResIsOk { is_ok } else { !is_ok }))
            }

            B::FsReadText => {
                let Value::Str(path) = &args[0] else {
                    unreachable!()
                };
                plain(match self.driver().fs_read_text(path.as_ref()) {
                    Ok(text) => self.ok_value(Value::str(text)),
                    Err(e) => self.err_value(self.fs_error(&e, path)),
                })
            }
            B::FsWriteText => {
                let (Value::Str(path), Value::Str(text)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(
                    match self.driver().fs_write_text(path.as_ref(), text.as_ref()) {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(e) => self.err_value(self.fs_error(&e, path)),
                    },
                )
            }
            B::FsExists => {
                let Value::Str(path) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Bool(self.driver().fs_exists(path.as_ref())))
            }
            B::FsListDir => {
                let Value::Str(path) = &args[0] else {
                    unreachable!()
                };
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
                let Value::Str(name) = &args[0] else {
                    unreachable!()
                };
                match self.driver().env_var(name.as_ref()) {
                    Some(value) => plain(self.some_value(Value::str(value))),
                    None => plain(self.builtin_none()),
                }
            }
            B::TimeNowMs => plain(Value::Int(self.driver().now_ms())),
            B::TimeSleepMs => {
                let Value::Int(ms) = args[0] else {
                    unreachable!()
                };
                if ms < 0 {
                    return Err(self.panic_at(module, span, "sleep_ms needs a duration >= 0"));
                }
                self.driver().sleep_ms(ms as u64);
                plain(Value::unit())
            }
            B::RandomInt => {
                let (Value::Int(low), Value::Int(high)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                if low > high {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("random.int needs low <= high, got {low} and {high}"),
                    ));
                }
                let span_len = (*high as i128 - *low as i128 + 1) as u128;
                let draw = (self.driver().entropy() as u128) % span_len;
                plain(Value::Int((*low as i128 + draw as i128) as i64))
            }
            // Scheduling lives in the machine, not in a host call: only the VM
            // can park the caller. The tree-walker is the frozen v0.1 backend.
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
                Err(e) => Err(self.panic_at(module, span, format!("stdin failed: {e}"))),
            },
            B::IoEprint => {
                let Value::Str(text) = &args[0] else {
                    unreachable!()
                };
                self.driver().stderr(text).map_err(|error| {
                    self.panic_at(module, span, format!("stderr failed: {error}"))
                })?;
                plain(Value::unit())
            }
            B::Exit => {
                let Value::Int(code) = args[0] else {
                    unreachable!()
                };
                let code = u8::try_from(code).map_err(|_| {
                    self.panic_at(module, span, format!("invalid exit code {code}"))
                })?;
                self.driver().request_exit(code);
                let mut reason = self.panic_at(module, span, format!("exit({code})"));
                reason.cause = crate::execution::FailureCause::Termination(code);
                Err(reason)
            }
        }
    }

    pub fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Heap::new(vec![inner]),
        }
    }

    fn checked_int(&self, answer: Option<i64>) -> Value {
        match answer {
            Some(v) => self.some_value(Value::Int(v)),
            None => self.builtin_none(),
        }
    }

    fn checked_float_value(&self, answer: Option<f64>) -> Value {
        match answer {
            Some(v) => self.some_value(Value::Float(v)),
            None => self.builtin_none(),
        }
    }

    pub fn builtin_none(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Heap::new(Vec::new()),
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_arguments_keep_their_original_parameter_identity() {
        let mut args = BuiltinArgs::new(
            vec![Value::Int(1), Value::Int(2), Value::Int(3)],
            &[false, true, false],
        );
        assert!(matches!(args.swap_remove(0), Value::Int(1)));
        let retained = args.retained(&[false, true, false]);
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].param, 1);
        assert!(matches!(retained[0].value, Value::Int(2)));
    }

    #[test]
    fn unretained_arguments_reuse_the_call_buffer() {
        let values = vec![Value::Int(1), Value::Int(2)];
        let allocation = values.as_ptr();
        let args = BuiltinArgs::new(values, &[false, false]);
        assert!(args.params.is_none());
        assert_eq!(args.values.as_ptr(), allocation);
    }

    #[test]
    fn an_all_false_retain_mask_allocates_nothing() {
        let mut retain = RetainMask::default();
        retain.push(false);
        retain.push(false);
        assert!(retain.as_slice().is_empty());

        retain.push(true);
        retain.push(false);
        assert_eq!(retain.as_slice(), [false, false, true, false]);
    }
}
