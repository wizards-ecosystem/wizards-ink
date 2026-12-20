//! The prelude and `std` primitives, shared by every backend through [`Host`].

mod bytes;
mod capabilities;
mod net;
pub(crate) mod number;
mod process;
mod secrets;

pub use capabilities::CapabilityState;
pub use process::{Prepared, WaitKind, wait_kind};

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::VecDeque;

use crate::execution::MemoryCharge;
use crate::interp::Panic;
use crate::interp::heap::{BlockSlot, PayloadSlot};
use crate::interp::value::{
    Fault, Heap, MapKey, Scalar, Value, WzBytes, WzList, WzMap, WzSet, WzString, checked_float,
    compare_values, float_binary, render_debug, repeat_text, slice_string, values_equal,
};
use crate::runtime::files::{FsReply, FsRequest, failure_error};
use crate::runtime::host::Stream;
use wizir::builtin::Builtin;
use wizir::expr::BinOp;
use wizir::ids::ModuleId;
use wizir::numeric::{
    Family, FloatKind, IntFault, IntKind, IntOp, RawFloat, Target, overflow_message,
};
use wizir::run_world::RunWorld;
use wizir::span::Span;

pub type Outcome = Result<BuiltinSuccess, BuiltinFailure>;
type RawOutcome = Result<(Value, Option<Value>), Box<Panic>>;

pub const STDOUT_FAILED: &str = "write to standard output failed";
const STDERR_FAILED: &str = "write to standard error failed";
const STDIN_FAILED: &str = "read from standard input failed";

pub(crate) enum Output<'input> {
    Line(&'input str),
    Error(&'input str),
    Bytes(&'input [u8]),
    Flush,
}

impl Output<'_> {
    pub(crate) fn send(
        self,
        driver: &mut dyn crate::runtime::RuntimeDriver,
    ) -> Result<(), &'static str> {
        match self {
            Self::Line(text) => driver
                .stdout(format!("{text}\n").as_bytes())
                .map_err(|_| STDOUT_FAILED),
            Self::Error(text) => driver.stderr(text).map_err(|_| STDERR_FAILED),
            Self::Bytes(bytes) => driver.stdout(bytes).map_err(|_| STDOUT_FAILED),
            Self::Flush => driver.flush().map_err(|_| STDOUT_FAILED),
        }
    }
}

/// What a builtin needs from whichever machine is running it.
pub trait Host {
    fn reserve(
        &self,
        _module: ModuleId,
        _span: Span,
        _bytes: usize,
    ) -> Result<Option<MemoryCharge>, Box<Panic>> {
        Ok(None)
    }
    fn world(&self) -> &RunWorld;
    fn driver(&mut self) -> &mut dyn crate::runtime::RuntimeDriver;
    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic>;
    fn capability_state(&mut self) -> &mut CapabilityState;
    /// The root a `test` block's launch minted; `None` outside a test.
    fn root(&self) -> Option<Value>;
}

/// Whether a builtin takes a failure checkpoint and may park; waking re-runs the instruction, so
/// each is written to be restartable.
pub fn scheduling(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::TaskJoin
            | Builtin::TaskCancel
            | Builtin::ChanNew
            | Builtin::ChanSend
            | Builtin::ChanReceive
            | Builtin::ChanClose
    ) || wait_kind(kind).is_some()
}

pub fn component_operation(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::ComponentInstantiate | Builtin::ComponentCall | Builtin::ComponentClose
    )
}

/// A foreign call can reenter compiled code. Dispatch it outside the
/// generated register window, after the current entry has returned.
pub fn foreign_operation(kind: Builtin) -> bool {
    component_operation(kind) || matches!(kind, Builtin::NativeCall | Builtin::NativeTwin)
}

/// Whether [`Host::builtin`] runs the builtin to its end by itself: it neither parks nor reaches a
/// component or a foreign library, which the machine running it dispatches.
pub fn runs_on_host(kind: Builtin) -> bool {
    !scheduling(kind) && !foreign_operation(kind)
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

#[derive(Default, Debug)]
pub struct RetainMask {
    leading_false: usize,
    values: Vec<bool>,
}

impl RetainMask {
    pub fn push(&mut self, retained: bool) {
        if self.values.is_empty() {
            if !retained {
                self.leading_false += 1;
                return;
            }
            self.values.resize(self.leading_false, false);
        }
        self.values.push(retained);
    }

    pub fn as_slice(&self) -> &[bool] {
        &self.values
    }

    pub fn clear(&mut self) {
        self.leading_false = 0;
        self.values.clear();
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

    #[inline(always)]
    fn int(&self, index: usize) -> i64 {
        let Value::Int(value) = self.values[index] else {
            unreachable!("a checked Int argument")
        };
        value
    }

    #[inline(always)]
    fn variant(&self, index: usize) -> u32 {
        let Some((_, variant)) = self.values[index].variant_of() else {
            unreachable!("a checked enum argument")
        };
        variant
    }

    #[inline(always)]
    fn text(&self, index: usize) -> &WzString {
        let Value::Str(text) = &self.values[index] else {
            unreachable!("a checked Str argument")
        };
        text
    }

    #[inline(always)]
    fn fault(&self, index: usize) -> &Fault {
        let Value::Fault(fault) = &self.values[index] else {
            unreachable!("a checked Fault argument")
        };
        fault
    }

    #[inline(always)]
    fn bytes(&self, index: usize) -> &WzBytes {
        let Value::Bytes(bytes) = &self.values[index] else {
            unreachable!("a checked Bytes argument")
        };
        bytes
    }

    #[inline(always)]
    fn list(&self, index: usize) -> &WzList {
        let Value::List(items) = &self.values[index] else {
            unreachable!("a checked List argument")
        };
        items
    }

    #[inline(always)]
    fn float(&self, index: usize) -> f64 {
        let Value::Float(value) = self.values[index] else {
            unreachable!("a checked Float argument")
        };
        value
    }

    #[inline(always)]
    fn raw(&self, index: usize) -> RawFloat {
        let Value::Raw(value) = self.values[index] else {
            unreachable!("a checked Raw argument")
        };
        value
    }

    #[inline(always)]
    fn map(&self, index: usize) -> &Heap<WzMap> {
        let Value::Map(map) = &self.values[index] else {
            unreachable!("a checked Map argument")
        };
        map
    }

    #[inline(always)]
    fn set(&self, index: usize) -> &Heap<WzSet> {
        let Value::Set(set) = &self.values[index] else {
            unreachable!("a checked Set argument")
        };
        set
    }

    #[inline(always)]
    fn deque(&self, index: usize) -> &Heap<VecDeque<Value>> {
        let Value::Deque(deque) = &self.values[index] else {
            unreachable!("a checked Deque argument")
        };
        deque
    }

    #[inline(always)]
    fn heap(&self, index: usize) -> &Heap<Vec<Value>> {
        let Value::Heap(items) = &self.values[index] else {
            unreachable!("a checked Heap argument")
        };
        items
    }

    fn prepare_list<E>(
        &mut self,
        additional: usize,
        incoming: Option<Scalar>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<(), E> {
        let Value::List(items) = &mut self.values[0] else {
            unreachable!("a checked List argument")
        };
        items.prepare_write(additional, incoming, reserve)
    }

    #[inline(always)]
    fn pop_list(&mut self) -> WzList {
        let Value::List(items) = self.pop().expect("an argument") else {
            unreachable!("a checked List argument")
        };
        items
    }

    #[inline(always)]
    fn pop_deque(&mut self) -> Heap<VecDeque<Value>> {
        let Value::Deque(deque) = self.pop().expect("an argument") else {
            unreachable!("a checked Deque argument")
        };
        deque
    }

    #[inline(always)]
    fn pop_heap(&mut self) -> Heap<Vec<Value>> {
        let Value::Heap(items) = self.pop().expect("an argument") else {
            unreachable!("a checked Heap argument")
        };
        items
    }

    #[inline(always)]
    fn pop_bytes(&mut self) -> WzBytes {
        let Value::Bytes(bytes) = self.pop().expect("an argument") else {
            unreachable!("a checked Bytes argument")
        };
        bytes
    }

    #[inline(always)]
    fn take_first_list(&mut self) -> WzList {
        let Value::List(items) = self.swap_remove(0) else {
            unreachable!("a checked List argument")
        };
        items
    }

    #[inline(always)]
    fn take_first_set(&mut self) -> Heap<WzSet> {
        let Value::Set(set) = self.swap_remove(0) else {
            unreachable!("a checked Set argument")
        };
        set
    }

    #[inline(always)]
    fn take_first_bytes(&mut self) -> WzBytes {
        let Value::Bytes(bytes) = self.swap_remove(0) else {
            unreachable!("a checked Bytes argument")
        };
        bytes
    }

    /// The arguments a retaining builtin hands back, taken out of `self`.
    fn retained(&mut self, retain: &[bool]) -> Vec<OwnedValue> {
        let Some(params) = &mut self.params else {
            return Vec::new();
        };
        let mut owned: Vec<_> = params
            .drain(..)
            .zip(self.values.drain(..))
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
    /// One builtin's result plus, for inout builtins, the first argument's new value. It takes
    /// `args` and leaves the emptied storage there for the caller's next call.
    pub fn builtin(
        &mut self,
        kind: Builtin,
        args: &mut Vec<Value>,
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
        let mut owned = BuiltinArgs::new(std::mem::take(args), retain);
        let outcome = match self.evaluate_builtin(kind, &mut owned, module, span) {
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
        owned.values.clear();
        *args = owned.values;
        outcome
    }

    #[expect(clippy::too_many_lines, reason = "one arm per builtin")]
    fn evaluate_builtin(
        &mut self,
        kind: Builtin,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use Builtin as B;

        let plain = |value: Value| Ok((value, None));
        let reserve = |bytes| self.reserve(module, span, bytes);
        let option = |value| self.try_option_value(value, reserve);
        match kind {
            B::ListNew => plain(Value::List(WzList::try_from_values(
                std::iter::empty(),
                None,
                reserve,
            )?)),
            B::MapNew => plain(Value::Map(
                Heap::reserve_with(0, reserve)?.fill(WzMap::default()),
            )),
            B::SetNew => plain(Value::Set(
                Heap::reserve_with(0, reserve)?.fill(WzSet::default()),
            )),
            B::DequeNew => plain(Value::Deque(
                Heap::reserve_with(0, reserve)?.fill(VecDeque::new()),
            )),
            B::Print => self.output(Output::Line(args.text(0)), module, span),
            B::Panic => {
                let text = args.text(0);
                Err(self.panic_at(module, span, text.to_string()))
            }
            B::Sqrt => {
                let float = args.float(0);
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
                let float = args.float(0);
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
                let (left, right) = (args.float(0), args.float(1));
                let value = match (kind, compare_values(self.world().desc, &args[0], &args[1])) {
                    (B::MinFloat, Ordering::Greater) | (B::MaxFloat, Ordering::Less) => right,
                    _ => left,
                };
                plain(Value::Float(
                    checked_float(value).expect("min and max return one finite operand"),
                ))
            }
            B::Convert { to, checked } => plain(self.convert(to, checked, &args[0], module, span)?),
            B::Integer(family, op) => {
                plain(self.integer_operation(family, op, args, module, span)?)
            }
            B::ToBits => {
                let raw = args.raw(0);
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
                let raw = args.raw(0);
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
                let (left, right) = (args.float(0), args.float(1));
                let op = match kind {
                    B::CheckedAddFloat => BinOp::Add,
                    B::CheckedSubFloat => BinOp::Sub,
                    B::CheckedMulFloat => BinOp::Mul,
                    B::CheckedDivFloat => BinOp::Div,
                    _ => BinOp::Rem,
                };
                plain(option(
                    float_binary(op, left, right).ok().map(Value::Float),
                )?)
            }
            B::CheckedSqrt => {
                let float = args.float(0);
                plain(option(checked_float(float.sqrt()).ok().map(Value::Float))?)
            }

            B::ListPush => {
                args.prepare_list(1, Scalar::of(&args[1]), reserve)?;
                let element = args.pop().expect("an argument");
                let mut items = args.pop_list();
                items.push(element);
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListPop => {
                let value = if args.list(0).is_empty() {
                    self.none_value()
                } else {
                    let payload = PayloadSlot::reserve(reserve)?;
                    args.prepare_list(0, None, reserve)?;
                    let Value::List(items) = &mut args[0] else {
                        unreachable!()
                    };
                    payload.variant(
                        self.world().option,
                        0,
                        items.pop().expect("a nonempty list"),
                    )
                };
                Ok((value, Some(Value::List(args.pop_list()))))
            }
            B::ListLen => {
                let items = args.list(0);
                plain(Value::Int(items.len() as i64))
            }
            B::ListContains => {
                let items = args.list(0);
                let found = items.iter().any(|value| values_equal(&value, &args[1]));
                plain(Value::Bool(found))
            }
            B::ListSort => {
                args.prepare_list(0, None, reserve)?;
                let mut items = args.take_first_list();
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListConcat => {
                args.prepare_list(args.list(1).len(), args.list(1).flat(), reserve)?;
                let right = args.pop_list();
                let left = args.pop_list();
                plain(Value::List(left.concat(right)))
            }
            B::ListIndexOf => {
                let items = args.list(0);
                let found = items
                    .iter()
                    .position(|value| values_equal(&value, &args[1]));
                plain(option(found.map(|index| Value::Int(index as i64)))?)
            }
            B::ListInsertionPoint => plain(self.list_insertion_point(args)),
            B::ListSorted => {
                args.prepare_list(0, None, reserve)?;
                let mut items = args.take_first_list();
                let desc = self.world().desc;
                items.sort_by(|left, right| compare_values(desc, left, right));
                plain(Value::List(items))
            }
            B::ListMin | B::ListMax => plain(option(self.list_extreme(kind, args))?),
            B::ListSwap => self.list_swap(args, module, span),
            B::ListGet => {
                let index = args.int(1);
                let items = args.list(0);
                let answer = usize::try_from(index)
                    .ok()
                    .and_then(|index| items.get(index))
                    .map(Cow::into_owned);
                plain(option(answer)?)
            }
            B::ListJoin => plain(joined_list(args, reserve)?),

            B::MapLen => {
                let map = args.map(0);
                plain(Value::Int(map.len() as i64))
            }
            B::MapContainsKey => {
                let map = args.map(0);
                let key = MapKey::try_of(&args[1], reserve)?.expect("key type survived checking");
                plain(Value::Bool(map.contains(&key)))
            }
            B::MapRemove => {
                let key = MapKey::try_of(&args[1], reserve)?.expect("key type survived checking");
                let Value::Map(map) = &mut args[0] else {
                    unreachable!("a checked Map argument")
                };
                let removed = if map.contains(&key) {
                    let payload = PayloadSlot::reserve(reserve)?;
                    map.prepare_write(0, reserve)?;
                    payload.variant(
                        self.world().option,
                        0,
                        map.make_mut().remove(&key).expect("a present key"),
                    )
                } else {
                    self.none_value()
                };
                let Value::Map(map) = args.swap_remove(0) else {
                    unreachable!()
                };
                Ok((removed, Some(Value::Map(map))))
            }
            B::MapKeys | B::MapValues => {
                let map = args.map(0);
                let values = map.iter().map(|(key, value)| {
                    if kind == B::MapKeys {
                        key.try_to_value(reserve)
                    } else {
                        Ok(value.clone())
                    }
                });
                let mut values = values.peekable();
                let flat = values
                    .peek()
                    .and_then(|value| value.as_ref().ok())
                    .and_then(Scalar::of);
                plain(Value::List(WzList::try_collect(
                    map.len(),
                    values,
                    flat,
                    reserve,
                )?))
            }

            B::MapFirst => {
                let map = args.map(0);
                let Some((key, value)) = map.iter().next() else {
                    return plain(self.none_value());
                };
                let pair = BlockSlot::<2>::reserve(reserve)?
                    .pair(key.try_to_value(reserve)?, value.clone());
                plain(option(Some(pair))?)
            }
            B::SetAdd | B::SetRemove => {
                let element =
                    MapKey::try_of(&args[1], reserve)?.expect("set element type survived checking");
                let Value::Set(set) = &mut args[0] else {
                    unreachable!("a checked Set argument")
                };
                let present = set.contains(&element);
                let adding = kind == B::SetAdd;
                if adding != present {
                    set.prepare_write(usize::from(adding), reserve)?;
                    if adding {
                        set.make_mut().insert(element);
                    } else {
                        set.make_mut().remove(&element);
                    }
                }
                let result = if adding {
                    Value::unit()
                } else {
                    Value::Bool(present)
                };
                Ok((result, Some(Value::Set(args.take_first_set()))))
            }
            B::SetLen => {
                let set = args.set(0);
                plain(Value::Int(set.len() as i64))
            }
            B::SetContains => {
                let set = args.set(0);
                let element =
                    MapKey::try_of(&args[1], reserve)?.expect("set element type survived checking");
                plain(Value::Bool(set.contains(&element)))
            }
            B::SetUnion | B::SetIntersect | B::SetDifference => {
                plain(set_algebra(kind, args, reserve)?)
            }

            B::DequePushFront | B::DequePushBack => {
                args[0].prepare_queue(1, reserve)?;
                let element = args.pop().expect("an argument");
                let mut deque = args.pop_deque();
                if kind == B::DequePushFront {
                    deque.make_mut().push_front(element);
                } else {
                    deque.make_mut().push_back(element);
                }
                Ok((Value::unit(), Some(Value::Deque(deque))))
            }
            B::DequePopFront | B::DequePopBack => {
                if args.deque(0).is_empty() {
                    return Ok((self.none_value(), Some(Value::Deque(args.pop_deque()))));
                }
                let payload = PayloadSlot::reserve(reserve)?;
                args[0].prepare_queue(0, reserve)?;
                let mut deque = args.pop_deque();
                let popped = if kind == B::DequePopFront {
                    deque.make_mut().pop_front()
                } else {
                    deque.make_mut().pop_back()
                };
                Ok((
                    payload.variant(self.world().option, 0, popped.expect("a nonempty deque")),
                    Some(Value::Deque(deque)),
                ))
            }
            B::DequeFront | B::DequeBack => {
                let deque = args.deque(0);
                let found = if kind == B::DequeFront {
                    deque.front()
                } else {
                    deque.back()
                };
                plain(option(found.cloned())?)
            }
            B::DequeLen => {
                let deque = args.deque(0);
                plain(Value::Int(deque.len() as i64))
            }

            B::HeapNew => plain(Value::Heap(
                Heap::reserve_with(0, reserve)?.fill(Vec::new()),
            )),
            B::HeapPush => {
                args[0].prepare_queue(1, reserve)?;
                Ok(self.heap_push(args))
            }
            B::HeapPop => {
                if args.heap(0).is_empty() {
                    return Ok((self.none_value(), Some(Value::Heap(args.pop_heap()))));
                }
                let payload = PayloadSlot::reserve(reserve)?;
                args[0].prepare_queue(0, reserve)?;
                Ok(self.heap_pop(args, payload))
            }
            B::HeapPeek => {
                let items = args.heap(0);
                plain(option(items.first().cloned())?)
            }
            B::HeapLen => {
                let items = args.heap(0);
                plain(Value::Int(items.len() as i64))
            }
            B::StrLen => {
                let text = args.text(0);
                plain(Value::Int(text.chars().count() as i64))
            }
            B::StrByteCount => {
                let text = args.text(0);
                plain(Value::Int(text.len() as i64))
            }
            B::StrSlice | B::StrByteSlice => {
                let (text, range) = (args.text(0), &args[1]);
                let sliced = slice_string(text, range, self.world().range, kind == B::StrByteSlice)
                    .map_err(|message| self.panic_at(module, span, message))?;
                plain(Value::try_text(sliced, reserve)?)
            }
            B::StrChars => {
                let text = args.text(0);
                plain(Value::List(WzList::try_collect(
                    text.chars().count(),
                    text.chars().map(|ch| Ok(Value::character(ch))),
                    None,
                    reserve,
                )?))
            }
            B::StrCodePoint => self.str_code_point(args, module, span),
            B::IntCharacter => {
                let number = args.int(0);
                let found = u32::try_from(number).ok().and_then(char::from_u32);
                plain(option(found.map(Value::character))?)
            }
            B::StrRepeat => self.str_repeat(args, module, span),
            B::StrIsAsciiDigit
            | B::StrIsAsciiAlpha
            | B::StrIsAsciiAlphanumeric
            | B::StrIsAsciiSpace
            | B::StrIsAlpha
            | B::StrIsSpace => plain(Value::Bool(character_class(kind, args.text(0)))),
            B::StrLines => {
                let text = args.text(0);
                plain(text_list(text.lines(), reserve)?)
            }
            B::StrSplit => {
                let text = args.text(0);
                let separator = args.text(1);
                if separator.is_empty() {
                    return Err(self.panic_at(module, span, "split separator must not be empty"));
                }
                plain(text_list(text.split(separator.as_ref()), reserve)?)
            }
            B::StrTrim => {
                let text = args.text(0);
                plain(Value::try_text(text.trim(), reserve)?)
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
                plain(Value::try_join(text.split(from.as_ref()), to, reserve)?)
            }
            B::StrToUpper => {
                let text = args.text(0);
                plain(Value::try_text(text.to_uppercase(), reserve)?)
            }
            B::StrToLower => {
                let text = args.text(0);
                plain(Value::try_text(text.to_lowercase(), reserve)?)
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
            B::StrParseFloat32 => {
                let text = args.text(0);
                plain(match text.parse::<f32>() {
                    Ok(single) => self.ok_value(Value::Raw(RawFloat::from_f32(single))),
                    Err(_) => self.err_value(self.parse_error(text)),
                })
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
            B::ResUnwrapOr => {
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
                    let Value::Enum(payload) = &args[0] else {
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
                plain(match self.driver().fs_read_text(&path.as_ref().into()) {
                    Ok(text) => self.ok_value(Value::try_text(text, |bytes| {
                        self.reserve(module, span, bytes)
                    })?),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::FsWriteText => {
                let path = args.text(0);
                let text = args.text(1);
                plain(
                    match self
                        .driver()
                        .fs_write_text(&path.as_ref().into(), text.as_ref())
                    {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(error) => self.err_value(self.fs_error(&error, path)),
                    },
                )
            }
            B::FsExists => {
                let path = args.text(0);
                plain(Value::Bool(self.driver().fs_exists(&path.as_ref().into())))
            }
            B::FsListDir => {
                let path = args.text(0);
                plain(match self.driver().fs_list_dir(&path.as_ref().into()) {
                    Ok(names) => self.ok_value(text_list(names.iter().map(String::as_str), |n| {
                        self.reserve(module, span, n)
                    })?),
                    Err(error) => self.err_value(self.fs_error(&error, path)),
                })
            }
            B::FsCanonical | B::FsCanonicalEntry => {
                let path = args.text(0);
                let request = FsRequest::Canonical {
                    dir: None,
                    path: path.as_ref().into(),
                    follow: kind == B::FsCanonical,
                };
                plain(match self.driver().fs(request) {
                    Ok(FsReply::Path(found)) => self.ok_value(Value::try_text(found, |bytes| {
                        self.reserve(module, span, bytes)
                    })?),
                    Ok(_) => unreachable!("a canonical path request answers a path"),
                    Err(failure) => self.err_value(self.fs_error(&failure_error(failure), path)),
                })
            }
            B::EnvArgs => {
                let args = self.driver().args().to_vec();
                plain(text_list(args.iter().map(String::as_str), |n| {
                    self.reserve(module, span, n)
                })?)
            }
            B::EnvExecutable => {
                let path = self.driver().executable();
                plain(
                    self.option_value(
                        path.map(|path| Value::try_text(path, |n| self.reserve(module, span, n)))
                            .transpose()?,
                    ),
                )
            }
            B::EnvVar => {
                let name = args.text(0);
                let value = self.driver().env_var(name.as_ref());
                plain(
                    self.option_value(
                        value
                            .map(|value| Value::try_text(value, |n| self.reserve(module, span, n)))
                            .transpose()?,
                    ),
                )
            }
            B::TimeNowMs => plain(Value::Int(self.driver().now_ms())),
            B::TimeMonotonicMs => plain(Value::Int(self.driver().monotonic_ms())),
            B::TimeSleepMs => self.sleep_blocking(args.int(0), module, span),
            B::RandomInt => self.random_int(args, module, span),
            // Only the VM can park the caller.
            B::TaskJoin
            | B::TaskCancel
            | B::ChanNew
            | B::ChanSend
            | B::ChanReceive
            | B::ChanClose => Err(self.panic_at(module, span, crate::interp::VM_ONLY)),
            B::ComponentInstantiate | B::ComponentCall | B::ComponentClose => {
                Err(self.panic_at(module, span, crate::interp::COMPONENT_VM_ONLY))
            }
            B::NativeCall | B::NativeTwin => {
                Err(self.panic_at(module, span, crate::interp::NATIVE_VM_ONLY))
            }
            B::RandomFloat => plain(self.random_unit()),
            B::IoReadLine => {
                let read = self.driver().read_line();
                self.line_read(read, module, span)
            }
            B::IoEprint => self.output(Output::Error(args.text(0)), module, span),
            B::IoWrite => self.output(Output::Bytes(args.text(0).as_bytes()), module, span),
            B::IoWriteBytes => self.output(Output::Bytes(args.bytes(0).as_slice()), module, span),
            B::IoFlush => self.output(Output::Flush, module, span),
            B::IoReadBytes => self.read_in(args.int(0), None, module, span),
            B::IoReadUntil => self.read_in(args.int(1), Some(args[0].as_byte()), module, span),
            B::IoIsTerminal => {
                let stream = Stream::of_variant(args.variant(0));
                plain(Value::Bool(self.driver().is_terminal(stream)))
            }
            B::Exit => self.exit(args, module, span),
            B::FaultKind => {
                let kind =
                    args.fault(0)
                        .panic
                        .cause
                        .fault_kind()
                        .unwrap_or(crate::execution::FaultKind::Panic) as u32;
                plain(Value::new_enum(self.world().fault_kind, kind, []))
            }
            B::FaultMessage => plain(Value::try_text(
                args.fault(0).panic.message.as_str(),
                reserve,
            )?),
            B::FaultSummary => plain(Value::try_text(
                args.fault(0).report.lines().next().unwrap_or_default(),
                reserve,
            )?),
            B::FaultReport => plain(Value::try_text(args.fault(0).report.as_str(), reserve)?),
            B::FaultSite => plain(Value::try_text(args.fault(0).site.as_str(), reserve)?),
            B::FaultRestarts => plain(Value::Int(i64::from(args.fault(0).restarts))),
            B::FaultSuppressed => plain(Value::List(WzList::try_from_values(
                args.fault(0)
                    .suppressed()
                    .into_iter()
                    .cloned()
                    .map(Value::Fault),
                None,
                reserve,
            )?)),
            B::FaultPropagate => Err(args.fault(0).propagate(module, span)),
            B::Cap(op) => self.capability_builtin(op, args, module, span),
        }
    }

    fn panic_at(&self, module: ModuleId, span: Span, message: impl Into<String>) -> Box<Panic> {
        self.raise(module, span, message.into())
    }

    fn output(&mut self, output: Output<'_>, module: ModuleId, span: Span) -> RawOutcome {
        output
            .send(self.driver())
            .map_err(|error| self.panic_at(module, span, error))?;
        Ok((Value::unit(), None))
    }

    /// Exactly `count` bytes of standard input, or through the first `until` among them, fewer only where it ends, `None` once it has ended.
    fn read_in(
        &mut self,
        count: i64,
        until: Option<u8>,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        let Ok(count) = usize::try_from(count) else {
            let call = if until.is_some() {
                "read_until"
            } else {
                "read_bytes"
            };
            return Err(self.panic_at(module, span, format!("{call} count {count} is negative")));
        };
        match self.driver().read_bytes(count, until) {
            Ok(None) => Ok((self.none_value(), None)),
            Ok(Some(bytes)) => Ok((
                self.some_value(Value::Bytes(WzBytes::try_from_vec(bytes, |n| {
                    self.reserve(module, span, n)
                })?)),
                None,
            )),
            Err(_) => Err(self.panic_at(module, span, STDIN_FAILED)),
        }
    }

    /// `read_line`'s answer from one line's octets: its one CR/LF ending removed, text if it is UTF-8 and a `Utf8Error` otherwise.
    fn line_read(
        &mut self,
        read: std::io::Result<Option<Vec<u8>>>,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        let mut line = match read {
            Ok(None) => return Ok((self.ok_value(self.none_value()), None)),
            Ok(Some(line)) => line,
            Err(_) => return Err(self.panic_at(module, span, STDIN_FAILED)),
        };
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        let answer = match String::from_utf8(line) {
            Ok(line) => self.ok_value(self.some_value(Value::try_text(line, |bytes| {
                self.reserve(module, span, bytes)
            })?)),
            Err(error) => {
                let at = Value::Int(error.utf8_error().valid_up_to() as i64);
                self.err_value(Value::new_struct(self.world().utf8_error, [at]))
            }
        };
        Ok((answer, None))
    }

    fn convert(
        &self,
        to: Target,
        checked: bool,
        source: &Value,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        let source = match source {
            Value::Float(value) => number::Number::Float(*value),
            Value::Raw(value) => number::Number::Raw(*value),
            _ => number::Number::Integer(source.as_integer().expect("an integer source")),
        };
        let answer = number::convert(source, to).map(|value| match value {
            number::Number::Integer(value) => Value::integer(value),
            number::Number::Float(value) => Value::Float(value),
            number::Number::Raw(value) => Value::Raw(value),
        });
        match (answer, checked) {
            (Some(value), false) => Ok(value),
            (Some(value), true) => {
                self.try_option_value(Some(value), |n| self.reserve(module, span, n))
            }
            (None, true) => Ok(self.none_value()),
            (None, false) => {
                let shown = number::shown(source);
                Err(self.panic_at(
                    module,
                    span,
                    format!("{shown} does not fit in {}", to.name()),
                ))
            }
        }
    }

    #[inline(always)]
    fn integer_operation(
        &self,
        family: Family,
        op: IntOp,
        args: &BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>> {
        let left = args[0].as_integer().expect("an integer argument");
        let (right, count) = match op {
            IntOp::Neg | IntOp::Abs => (None, None),
            IntOp::Shl | IntOp::Shr => (None, Some(args.int(1))),
            _ => (
                Some(args[1].as_integer().expect("an integer argument")),
                None,
            ),
        };
        match op.apply(family, left, right, count) {
            Ok(Some(value)) if family == Family::Checked => self
                .try_option_value(Some(Value::integer(value)), |n| {
                    self.reserve(module, span, n)
                }),
            Ok(Some(value)) => Ok(Value::integer(value)),
            Ok(None) => Ok(self.none_value()),
            Err(IntFault::DivideByZero) => Err(self.panic_at(module, span, "division by zero")),
            Err(IntFault::Overflow) => unreachable!("only `/` can overflow, and it answers"),
        }
    }

    #[inline(always)]
    fn try_option_value<E>(
        &self,
        value: Option<Value>,
        reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
    ) -> Result<Value, E> {
        Ok(match value {
            Some(value) => PayloadSlot::reserve(reserve)?.variant(self.world().option, 0, value),
            None => self.none_value(),
        })
    }

    fn option_value(&self, value: Option<Value>) -> Value {
        match value {
            Some(value) => self.some_value(value),
            None => self.none_value(),
        }
    }

    fn list_insertion_point(&self, args: &BuiltinArgs) -> Value {
        let items = args.list(0);
        let desc = self.world().desc;
        let (mut low, mut high) = (0usize, items.len());
        while low < high {
            let mid = low + (high - low) / 2;
            let item = items.get(mid).expect("a probe lies inside the list");
            if compare_values(desc, &item, &args[1]) == Ordering::Less {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Value::Int(low as i64)
    }

    fn list_extreme(&self, kind: Builtin, args: &BuiltinArgs) -> Option<Value> {
        let items = args.list(0);
        let desc = self.world().desc;
        let wanted = if kind == Builtin::ListMin {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        // Ties keep the earliest element, as two-argument `min` and `max` do.
        let found = items
            .iter()
            .fold(None::<Cow<'_, Value>>, |best, item| match best {
                Some(best) if compare_values(desc, &item, &best) != wanted => Some(best),
                _ => Some(item),
            });
        found.map(Cow::into_owned)
    }

    fn list_swap(&self, args: &mut BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let (first, second) = (args.int(1), args.int(2));
        let len = args.list(0).len();
        let valid = |number: i64| usize::try_from(number).ok().filter(|&number| number < len);
        let (Some(left), Some(right)) = (valid(first), valid(second)) else {
            return Err(self.panic_at(
                module,
                span,
                format!("swap({first}, {second}) is out of bounds (length {len})"),
            ));
        };
        args.prepare_list(0, None, |bytes| self.reserve(module, span, bytes))?;
        let mut items = args.take_first_list();
        items.swap(left, right);
        Ok((Value::unit(), Some(Value::List(items))))
    }

    fn heap_push(&self, args: &mut BuiltinArgs) -> (Value, Option<Value>) {
        let value = args.pop().expect("an argument");
        let mut items = args.pop_heap();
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
        (Value::unit(), Some(Value::Heap(items)))
    }

    fn heap_pop(&self, args: &mut BuiltinArgs, payload: PayloadSlot) -> (Value, Option<Value>) {
        let mut items = args.pop_heap();
        let heap = items.make_mut();
        let smallest = heap.swap_remove(0);
        sift_down(heap, self.world().desc);
        (
            payload.variant(self.world().option, 0, smallest),
            Some(Value::Heap(items)),
        )
    }

    fn str_code_point(&self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let code =
            code_point(args.text(0)).map_err(|message| self.panic_at(module, span, message))?;
        Ok((Value::Int(code), None))
    }

    fn str_repeat(&self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        let text = args.text(0);
        let count = args.int(1);
        if count < 0 {
            return Err(self.panic_at(module, span, format!("repeat count {count} is negative")));
        }
        let times = usize::try_from(count)
            .map_err(|_| self.panic_at(module, span, "repeat result is too large"))?;
        let len = text
            .len()
            .checked_mul(times)
            .ok_or_else(|| self.panic_at(module, span, "repeat result is too large"))?;
        let result = Value::try_build_text(
            len,
            |n| self.reserve(module, span, n),
            || repeat_text(text, times).map_err(|message| self.panic_at(module, span, message)),
        )?;
        Ok((result, None))
    }

    fn ok_value(&self, value: Value) -> Value {
        Value::new_enum(self.world().result, 0, [value])
    }

    fn err_value(&self, error: Value) -> Value {
        Value::new_enum(self.world().result, 1, [error])
    }

    fn parse_error(&self, text: &str) -> Value {
        Value::new_enum(self.world().parse_error, 0, [Value::str(text)])
    }

    fn fs_error(&self, error: &std::io::Error, path: &str) -> Value {
        let (variant, detail) = match error.kind() {
            std::io::ErrorKind::NotFound => (0, path.to_string()),
            std::io::ErrorKind::PermissionDenied => (1, path.to_string()),
            std::io::ErrorKind::Unsupported => (4, path.to_string()),
            _ => (2, format!("{path}: {error}")),
        };
        Value::new_enum(self.world().fs_error, variant, [Value::str(detail)])
    }

    fn random_int(&mut self, args: &BuiltinArgs, module: ModuleId, span: Span) -> RawOutcome {
        self.random_between(args.int(0), args.int(1), module, span)
    }

    fn random_between(&mut self, low: i64, high: i64, module: ModuleId, span: Span) -> RawOutcome {
        if low > high {
            return Err(self.panic_at(
                module,
                span,
                format!("random.int({low}, {high}) has its low bound above its high bound"),
            ));
        }
        let range_width = (i128::from(high) - i128::from(low) + 1) as u128;
        let draw = u128::from(self.driver().entropy()) % range_width;
        Ok((Value::Int((i128::from(low) + draw as i128) as i64), None))
    }

    fn random_unit(&mut self) -> Value {
        // 53 bits of mantissa, the widest draw that stays exact in f64.
        let bits = self.driver().entropy() >> 11;
        Value::Float(
            checked_float(bits as f64 / (1u64 << 53) as f64)
                .expect("random.float constructs a value in [0, 1)"),
        )
    }

    fn none_value(&self) -> Value {
        Value::new_enum(self.world().option, 1, [])
    }

    fn some_value(&self, inner: Value) -> Value {
        Value::new_enum(self.world().option, 0, [inner])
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

fn text_list<'text, E>(
    parts: impl Iterator<Item = &'text str> + Clone,
    reserve: impl Fn(usize) -> Result<Option<MemoryCharge>, E>,
) -> Result<Value, E> {
    let count = parts.clone().count();
    let values = parts.map(|part| Value::try_text(part, &reserve));
    WzList::try_collect(count, values, None, &reserve).map(Value::List)
}

fn joined_list<E>(
    args: &BuiltinArgs,
    reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
) -> Result<Value, E> {
    let parts = args.list(0).general().iter().map(|value| match value {
        Value::Str(text) => text.as_str(),
        _ => unreachable!("join element type survived checking"),
    });
    Value::try_join(parts, args.text(1), reserve)
}

fn set_algebra<E>(
    kind: Builtin,
    args: &BuiltinArgs,
    reserve: impl FnOnce(usize) -> Result<Option<MemoryCharge>, E>,
) -> Result<Value, E> {
    let (Value::Set(left), Value::Set(right)) = (&args[0], &args[1]) else {
        unreachable!("checked Set and Set arguments")
    };
    let capacity = match kind {
        Builtin::SetUnion => left.len().saturating_add(right.len()),
        Builtin::SetIntersect => left.len().min(right.len()),
        Builtin::SetDifference => left.len(),
        _ => unreachable!("set algebra"),
    };
    let mut result = WzSet::try_with_capacity(capacity, reserve)?;
    let members = result.make_mut();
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
    Ok(Value::Set(result))
}

pub(crate) fn code_point(text: &str) -> Result<i64, String> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(character), None) => Ok(i64::from(u32::from(character))),
        _ => Err(format!(
            "code_point expects one character, found {}",
            text.chars().count()
        )),
    }
}

pub(crate) fn character_class(kind: Builtin, text: &str) -> bool {
    let holds = |character: char| match kind {
        Builtin::StrIsAsciiDigit => character.is_ascii_digit(),
        Builtin::StrIsAsciiAlpha => character.is_ascii_alphabetic(),
        Builtin::StrIsAsciiAlphanumeric => character.is_ascii_alphanumeric(),
        Builtin::StrIsAlpha => character.is_alphabetic(),
        Builtin::StrIsSpace => character.is_whitespace(),
        _ => character == ' ' || character == '\t' || character == '\n' || character == '\r',
    };
    !text.is_empty() && text.chars().all(holds)
}

#[inline(always)]
fn take_payload(args: &mut BuiltinArgs) -> Value {
    let Value::Enum(mut payload) = args.swap_remove(0) else {
        unreachable!("a checked enum argument")
    };
    std::mem::replace(&mut payload.make_mut()[0], Value::unit())
}

fn sift_down(heap: &mut [Value], desc: wizir::ids::EnumId) {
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
