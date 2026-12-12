use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::rc::Rc;

use crate::term::Program;

/// `[G-VALUE]` for the sequential fragment, with the internal hole marker `move` writes.
#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Fixed(Width, i128),
    /// A finite binary64 value.
    Float(f64),
    /// A raw `Float32` or `Float64`, by its bits.
    Raw(Raw),
    Bool(bool),
    Str(Rc<str>),
    /// `()` is the empty tuple.
    Tuple(Rc<Vec<Self>>),
    Datum(Rc<Datum>),
    List(Rc<Vec<Self>>),
    /// Entries in insertion order; keys are unique under structural equality.
    Map(Rc<Vec<(Self, Self)>>),
    /// Members in insertion order.
    Set(Rc<Vec<Self>>),
    /// Front to back.
    Deque(Rc<Vec<Self>>),
    /// Its canonical pop order, smallest first.
    Heap(Rc<Vec<Self>>),
    /// `bytes(o*)` of `[P-BYTES]`: octets, a whole value like a list.
    Bytes(Rc<Vec<u8>>),
    Closure(Rc<Closure>),
    Fn(u32),
    /// `task(i)`: a handle, by the spawn that made it.
    Task(u32),
    /// `channel(i)`. The machine sees the step that releases the last value reaching it through the weak
    /// reference it keeps.
    Channel(Rc<ChanRef>),
    Fault(Rc<Fault>),
    Capability(Capability),
    /// `[P-SECRET]`'s sealed octets, which every rendering shows as `<redacted>`.
    Secret(Rc<Vec<u8>>),
    Hole,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Raw {
    F32(u32),
    F64(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RawWidth {
    F32,
    F64,
}

impl Raw {
    pub fn width(self) -> RawWidth {
        match self {
            Self::F32(_) => RawWidth::F32,
            Self::F64(_) => RawWidth::F64,
        }
    }

    pub fn value(self) -> f64 {
        match self {
            Self::F32(bits) => f64::from(f32::from_bits(bits)),
            Self::F64(bits) => f64::from_bits(bits),
        }
    }

    /// spec/03's arithmetic result in `width`: rounded once to nearest, and a NaN the positive quiet NaN.
    pub fn of(width: RawWidth, value: f64) -> Self {
        match width {
            RawWidth::F32 if value.is_nan() => Self::F32(0x7fc0_0000),
            RawWidth::F64 if value.is_nan() => Self::F64(0x7ff8_0000_0000_0000),
            RawWidth::F32 => Self::F32((value as f32).to_bits()),
            RawWidth::F64 => Self::F64(value.to_bits()),
        }
    }
}

/// A sealed value of `[P-CAP]`, which only its minting primitive builds.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Capability {
    /// The `Caps` a launch hands `main` (`[E-ROOT]`): the entry's ground effects, sorted; an open launch has no bounds.
    Root(Rc<[String]>),
    Console,
    /// `env.Vars`: the names it may see, every name when `None`.
    Vars(Option<Rc<BTreeSet<String>>>),
    Clock,
    Source,
}

#[derive(Debug)]
pub struct ChanRef(pub u32);

/// A `Fault`: the retained primary of a failed domain, with its restart count and the `supervise` site.
#[derive(Debug)]
pub struct Fault {
    pub(crate) failure: crate::machine::Failure,
    pub(crate) restarts: u32,
    pub(crate) site: crate::term::Site,
}

/// `ctor(d, c, v*)`. A resource's value carries the ghost tag law 3 counts it by.
#[derive(Clone, Debug)]
pub struct Datum {
    pub data: u32,
    pub ctor: u32,
    pub fields: Vec<Value>,
    pub tag: Option<Tag>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Tag(pub u64);

#[derive(Clone, Debug)]
pub struct Closure {
    pub code: u32,
    pub captures: Vec<Captured>,
}

/// A captured value, or a machine location shared with the frame that made the closure.
#[derive(Clone, Debug)]
pub enum Captured {
    Value(Value),
    Cell(Loc),
}

/// A machine location: a frame slot in the task's store, or a cell an escaping closure owns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Loc {
    Store(usize),
    Cell(usize),
}

/// Every fixed-width integer domain but `Int` and `Uint128`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Width {
    I8,
    I16,
    I32,
    I128,
    U8,
    U16,
    U32,
    U64,
}

impl Width {
    pub fn name(self) -> &'static str {
        match self {
            Self::I8 => "Int8",
            Self::I16 => "Int16",
            Self::I32 => "Int32",
            Self::I128 => "Int128",
            Self::U8 => "Uint8",
            Self::U16 => "Uint16",
            Self::U32 => "Uint32",
            Self::U64 => "Uint64",
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::U64 => 64,
            Self::I128 => 128,
        }
    }

    pub fn signed(self) -> bool {
        matches!(self, Self::I8 | Self::I16 | Self::I32 | Self::I128)
    }

    pub fn min(self) -> i128 {
        if self.signed() {
            if self == Self::I128 {
                i128::MIN
            } else {
                -(1i128 << (self.bits() - 1))
            }
        } else {
            0
        }
    }

    pub fn max(self) -> i128 {
        match self {
            Self::I128 => i128::MAX,
            width if width.signed() => (1i128 << (width.bits() - 1)) - 1,
            width => (1i128 << width.bits()) - 1,
        }
    }
}

impl Value {
    pub fn unit() -> Self {
        Self::Tuple(Rc::new(Vec::new()))
    }

    pub fn str(text: &str) -> Self {
        Self::Str(Rc::from(text))
    }

    pub fn datum(data: u32, ctor: u32, fields: Vec<Self>) -> Self {
        Self::Datum(Rc::new(Datum {
            data,
            ctor,
            fields,
            tag: None,
        }))
    }

    /// An integer of either representation, with its domain's name for messages.
    pub fn integer(&self) -> Option<(Option<Width>, i128)> {
        match self {
            Self::Int(value) => Some((None, i128::from(*value))),
            Self::Fixed(width, value) => Some((Some(*width), *value)),
            _ => None,
        }
    }

    pub fn of_integer(width: Option<Width>, value: i128) -> Self {
        match width {
            None => Self::Int(value as i64),
            Some(width) => Self::Fixed(width, value),
        }
    }

    pub fn is_hole(&self) -> bool {
        matches!(self, Self::Hole)
    }
}

pub fn domain_name(width: Option<Width>) -> &'static str {
    width.map_or("Int", Width::name)
}

/// Whether the value holds a resource leaf, so abandoning it is a plan rather than nothing.
pub fn owns_leaf(value: &Value) -> bool {
    match value {
        Value::Datum(datum) => datum.tag.is_some() || datum.fields.iter().any(owns_leaf),
        Value::Tuple(items) | Value::List(items) | Value::Deque(items) => {
            items.iter().any(owns_leaf)
        }
        Value::Map(entries) => entries.iter().any(|(_, item)| owns_leaf(item)),
        Value::Closure(closure) => closure.captures.iter().any(|captured| match captured {
            Captured::Value(value) => owns_leaf(value),
            Captured::Cell(_) => false,
        }),
        _ => false,
    }
}

/// The tags a value holds, for the owner monitor.
pub fn tags(value: &Value, found: &mut Vec<Tag>) {
    match value {
        Value::Datum(datum) => {
            found.extend(datum.tag);
            for field in &datum.fields {
                tags(field, found);
            }
        }
        Value::Tuple(items) | Value::List(items) | Value::Deque(items) => {
            for item in items.iter() {
                tags(item, found);
            }
        }
        Value::Map(entries) => {
            for (_, item) in entries.iter() {
                tags(item, found);
            }
        }
        Value::Closure(closure) => {
            for captured in &closure.captures {
                if let Captured::Value(value) = captured {
                    tags(value, found);
                }
            }
        }
        _ => {}
    }
}

/// Structural equality, left to right over the declaration.
pub fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Fixed(_, a), Value::Fixed(_, b)) => a == b,
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b) == Some(Ordering::Equal),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Str(a), Value::Str(b)) => a == b,
        (Value::Bytes(a), Value::Bytes(b)) => a == b,
        (Value::Tuple(a), Value::Tuple(b))
        | (Value::List(a), Value::List(b))
        | (Value::Deque(a), Value::Deque(b))
        | (Value::Heap(a), Value::Heap(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| equal(a, b))
        }
        (Value::Set(a), Value::Set(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|item| b.iter().any(|other| equal(item, other)))
        }
        (Value::Map(a), Value::Map(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, item)| {
                    b.iter()
                        .any(|(other, value)| equal(key, other) && equal(item, value))
                })
        }
        (Value::Datum(a), Value::Datum(b)) => {
            a.data == b.data
                && a.ctor == b.ctor
                && a.fields
                    .iter()
                    .zip(b.fields.iter())
                    .all(|(a, b)| equal(a, b))
        }
        _ => false,
    }
}

/// Structural order: constructors in declaration order, sequences lexicographically, and `Desc` reversed.
pub fn compare(program: &Program, left: &Value, right: &Value) -> Ordering {
    match (left, right) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Fixed(_, a), Value::Fixed(_, b)) => a.cmp(b),
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Str(a), Value::Str(b)) => a.cmp(b),
        (Value::Bytes(a), Value::Bytes(b)) => a.cmp(b),
        (Value::Tuple(a), Value::Tuple(b))
        | (Value::List(a), Value::List(b))
        | (Value::Deque(a), Value::Deque(b)) => sequence(program, a, b),
        (Value::Datum(a), Value::Datum(b)) => {
            let order = a
                .ctor
                .cmp(&b.ctor)
                .then_with(|| sequence(program, &a.fields, &b.fields));
            if a.data == program.desc {
                order.reverse()
            } else {
                order
            }
        }
        _ => Ordering::Equal,
    }
}

fn sequence(program: &Program, left: &[Value], right: &[Value]) -> Ordering {
    for (a, b) in left.iter().zip(right) {
        let order = compare(program, a, b);
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

/// `Show` at the top of a hole: a string is its own text.
pub fn display(program: &Program, value: &Value) -> String {
    if let Value::Str(text) = value {
        return text.to_string();
    }
    let mut text = String::new();
    debug(program, value, &mut text);
    text
}

/// `Show` inside a value: a string is quoted.
pub fn debug(program: &Program, value: &Value, text: &mut String) {
    match value {
        Value::Int(value) => write!(text, "{value}").expect("a String accepts every write"),
        Value::Fixed(_, value) => write!(text, "{value}").expect("a String accepts every write"),
        Value::Float(value) => write!(text, "{value:?}").expect("a String accepts every write"),
        Value::Raw(raw) => raw_shown(*raw, text),
        Value::Bool(value) => write!(text, "{value}").expect("a String accepts every write"),
        Value::Str(value) => write!(text, "{value:?}").expect("a String accepts every write"),
        Value::Tuple(items) => delimited(program, "(", ")", items, &[], text),
        Value::List(items) => delimited(program, "[", "]", items, &[], text),
        Value::Set(items) => delimited(program, "Set([", "])", items, &[], text),
        Value::Deque(items) => delimited(program, "Deque([", "])", items, &[], text),
        Value::Heap(items) => delimited(program, "Heap([", "])", items, &[], text),
        Value::Bytes(octets) => {
            text.push_str("Bytes[");
            for (index, octet) in octets.iter().enumerate() {
                if index > 0 {
                    text.push(' ');
                }
                write!(text, "{octet:02x}").expect("a String accepts every write");
            }
            text.push(']');
        }
        Value::Map(entries) if entries.is_empty() => text.push_str("[:]"),
        Value::Map(entries) => {
            text.push('[');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                debug(program, key, text);
                text.push_str(": ");
                debug(program, item, text);
            }
            text.push(']');
        }
        Value::Datum(datum) => {
            let data = &program.data[datum.data as usize];
            let ctor = &data.ctors[datum.ctor as usize];
            if datum.fields.is_empty() && !data.structure {
                text.push_str(&ctor.name);
                return;
            }
            let open = format!("{}(", ctor.name);
            delimited(program, &open, ")", &datum.fields, &ctor.labels, text);
        }
        Value::Closure(_) => text.push_str("fn(..)"),
        Value::Fn(code) => {
            text.push_str("fn ");
            text.push_str(&program.code[*code as usize].name);
        }
        Value::Task(_) => text.push_str("<task>"),
        Value::Channel(_) => text.push_str("<channel>"),
        Value::Fault(_) => text.push_str("<fault>"),
        Value::Capability(_) => text.push_str("<capability>"),
        Value::Secret(_) => text.push_str("<redacted>"),
        Value::Hole => text.push_str("<moved>"),
    }
}

/// spec/03's `Show` of a raw float: the shortest decimal that reads back in its own width, `inf`, or `nan(bits)`.
fn raw_shown(raw: Raw, text: &mut String) {
    let value = raw.value();
    let written = match raw {
        Raw::F32(bits) if value.is_nan() => write!(text, "nan(0x{bits:08x})"),
        Raw::F64(bits) if value.is_nan() => write!(text, "nan(0x{bits:016x})"),
        _ if value.is_infinite() => write!(text, "{}", if value < 0.0 { "-inf" } else { "inf" }),
        Raw::F32(bits) => write!(text, "{:?}", f32::from_bits(bits)),
        Raw::F64(bits) => write!(text, "{:?}", f64::from_bits(bits)),
    };
    written.expect("a String accepts every write");
}

fn delimited(
    program: &Program,
    open: &str,
    close: &str,
    items: &[Value],
    labels: &[Rc<str>],
    text: &mut String,
) {
    text.push_str(open);
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        if let Some(label) = labels.get(index) {
            text.push_str(label);
            text.push_str(": ");
        }
        debug(program, item, text);
    }
    text.push_str(close);
}
