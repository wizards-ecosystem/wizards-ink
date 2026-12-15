use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use crate::seq::{Holds, Seq};
use crate::table::Table;
use crate::term::{Domains, Program};

/// `[G-VALUE]` for the sequential fragment, with the internal hole marker `move` writes.
#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    /// A fixed-width integer; a `Uint128` holds its bits, so one past `i128::MAX` reads negative.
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
    List(Seq<Self>),
    Map(Table<Self>),
    Set(Table<()>),
    /// Front to back.
    Deque(Seq<Self>),
    /// Its canonical pop order, smallest first.
    Heap(Seq<Self>),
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
    /// The grant's bounds are fixed for the run and live on the program.
    Root(Rc<[String]>),
    Runner(Rc<crate::machine::process::Runner>),
    Net(crate::machine::net::Capability),
    Directory {
        lease: Rc<u64>,
        chain: Rc<[usize]>,
        read: bool,
        write: bool,
    },
    File {
        handle: u64,
        chain: Rc<[usize]>,
        write: bool,
    },
    Console,
    /// `env.Vars`: the names it may see, every name when `None`.
    Vars(Option<Rc<BTreeSet<String>>>),
    Clock,
    Source,
    /// `secrets.Source`.
    Secrets,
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

/// Every fixed-width integer domain but `Int`.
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
    U128,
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
            Self::U128 => "Uint128",
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::U64 => 64,
            Self::I128 | Self::U128 => 128,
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

    /// The largest value of the domain that an `i128` holds.
    pub fn max(self) -> i128 {
        match self {
            Self::I128 | Self::U128 => i128::MAX,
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

/// A resource leaf or a channel handle: what a cleanup plan or an owner count looks for.
impl Holds for Value {
    fn holds(&self) -> bool {
        match self {
            Self::Datum(datum) => datum.tag.is_some() || datum.fields.iter().any(Holds::holds),
            Self::Tuple(items) => items.iter().any(Holds::holds),
            Self::List(items) | Self::Deque(items) => items.holds(),
            Self::Map(entries) => entries.holds(),
            Self::Channel(_) => true,
            Self::Closure(closure) => closure.captures.iter().any(|captured| match captured {
                Captured::Value(value) => value.holds(),
                Captured::Cell(_) => false,
            }),
            _ => false,
        }
    }
}

/// Whether the value holds a resource leaf, so abandoning it is a plan rather than nothing.
pub fn owns_leaf(value: &Value) -> bool {
    match value {
        Value::Datum(datum) => datum.tag.is_some() || datum.fields.iter().any(owns_leaf),
        Value::Tuple(items) => items.iter().any(owns_leaf),
        Value::List(items) | Value::Deque(items) => items.held().into_iter().any(owns_leaf),
        Value::Map(entries) => entries.held().into_iter().any(owns_leaf),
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
        Value::Tuple(items) => {
            for item in items.iter() {
                tags(item, found);
            }
        }
        Value::List(items) | Value::Deque(items) => {
            for item in items.held() {
                tags(item, found);
            }
        }
        Value::Map(entries) => {
            for item in entries.held() {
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
        (Value::Tuple(a), Value::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| equal(a, b))
        }
        (Value::List(a), Value::List(b))
        | (Value::Deque(a), Value::Deque(b))
        | (Value::Heap(a), Value::Heap(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Value::Set(a), Value::Set(b)) => {
            a.len() == b.len() && a.keys().all(|item| b.contains(item))
        }
        (Value::Map(a), Value::Map(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, item)| b.get(key).is_some_and(|other| equal(item, other)))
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

pub(crate) fn integer_order(width: Option<Width>, left: i128, right: i128) -> Ordering {
    if width == Some(Width::U128) {
        (left as u128).cmp(&(right as u128))
    } else {
        left.cmp(&right)
    }
}

/// Structural order: constructors in declaration order, sequences lexicographically, and `Desc` reversed.
pub fn compare(program: &Program, left: &Value, right: &Value) -> Ordering {
    match (left, right) {
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::Fixed(width, a), Value::Fixed(_, b)) => integer_order(Some(*width), *a, *b),
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Str(a), Value::Str(b)) => a.cmp(b),
        (Value::Bytes(a), Value::Bytes(b)) => a.cmp(b),
        (Value::Tuple(a), Value::Tuple(b)) => sequence(program, a.iter(), b.iter()),
        (Value::List(a), Value::List(b)) | (Value::Deque(a), Value::Deque(b)) => {
            sequence(program, a.iter(), b.iter())
        }
        (Value::Datum(a), Value::Datum(b)) => {
            let order = a
                .ctor
                .cmp(&b.ctor)
                .then_with(|| sequence(program, a.fields.iter(), b.fields.iter()));
            if a.data == program.desc {
                order.reverse()
            } else {
                order
            }
        }
        _ => Ordering::Equal,
    }
}

fn sequence<'value>(
    program: &Program,
    left: impl ExactSizeIterator<Item = &'value Value>,
    right: impl ExactSizeIterator<Item = &'value Value>,
) -> Ordering {
    let lengths = left.len().cmp(&right.len());
    for (a, b) in left.zip(right) {
        let order = compare(program, a, b);
        if order != Ordering::Equal {
            return order;
        }
    }
    lengths
}

/// A hash that agrees with `equal`: a set or a map hashes its entries in any order.
pub fn hashed(value: &Value) -> u64 {
    let mut state = DefaultHasher::new();
    hash(value, &mut state);
    state.finish()
}

fn hash(value: &Value, state: &mut DefaultHasher) {
    std::mem::discriminant(value).hash(state);
    match value {
        Value::Int(value) => value.hash(state),
        Value::Fixed(_, value) => value.hash(state),
        Value::Float(value) => (value + 0.0).to_bits().hash(state),
        Value::Bool(value) => value.hash(state),
        Value::Str(text) => text.hash(state),
        Value::Bytes(octets) => octets.hash(state),
        Value::Tuple(items) => {
            for item in items.iter() {
                hash(item, state);
            }
        }
        Value::List(items) | Value::Deque(items) | Value::Heap(items) => {
            for item in items {
                hash(item, state);
            }
        }
        Value::Datum(datum) => {
            (datum.data, datum.ctor).hash(state);
            for field in &datum.fields {
                hash(field, state);
            }
        }
        Value::Set(members) => members
            .keys()
            .fold(0u64, |sum, member| sum.wrapping_add(hashed(member)))
            .hash(state),
        Value::Map(entries) => entries
            .iter()
            .fold(0u64, |sum, (key, item)| {
                sum.wrapping_add(hashed(key) ^ hashed(item).rotate_left(1))
            })
            .hash(state),
        _ => {}
    }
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
        Value::Fixed(Width::U128, bits) => {
            write!(text, "{}", *bits as u128).expect("a String accepts every write");
        }
        Value::Fixed(_, value) => write!(text, "{value}").expect("a String accepts every write"),
        Value::Float(value) => write!(text, "{value:?}").expect("a String accepts every write"),
        Value::Raw(raw) => raw_shown(*raw, text),
        Value::Bool(value) => write!(text, "{value}").expect("a String accepts every write"),
        Value::Str(value) => write!(text, "{value:?}").expect("a String accepts every write"),
        Value::Tuple(items) => delimited(program, "(", ")", items.iter(), &[], text),
        Value::List(items) => delimited(program, "[", "]", items.iter(), &[], text),
        Value::Set(items) => delimited(program, "Set([", "])", items.keys(), &[], text),
        Value::Deque(items) => delimited(program, "Deque([", "])", items.iter(), &[], text),
        Value::Heap(items) => delimited(program, "Heap([", "])", items.iter(), &[], text),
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
        Value::Datum(datum) if datum.data == program.capabilities.denial => {
            let [_, Value::Str(required), Value::Str(granted), _] = datum.fields.as_slice() else {
                unreachable!("a checked Denial")
            };
            write!(
                text,
                "the capability you hold does not include {required}; it holds {granted}"
            )
            .expect("a String accepts every write");
        }
        Value::Datum(datum) => {
            if let Some(domains) = program.domains
                && domain(program, domains, datum, text)
            {
                return;
            }
            let data = &program.data[datum.data as usize];
            let ctor = &data.ctors[datum.ctor as usize];
            if datum.fields.is_empty() && !data.structure {
                text.push_str(&ctor.name);
                return;
            }
            let open = format!("{}(", ctor.name);
            delimited(program, &open, ")", datum.fields.iter(), &ctor.labels, text);
        }
        Value::Closure(_) => text.push_str("fn(..)"),
        Value::Fn(code) => {
            text.push_str("fn ");
            text.push_str(program.code[*code as usize].name());
        }
        Value::Task(_) => text.push_str("<task>"),
        Value::Channel(_) => text.push_str("<channel>"),
        Value::Fault(_) => text.push_str("<fault>"),
        Value::Capability(_) => text.push_str("<capability>"),
        Value::Secret(_) => text.push_str("<redacted>"),
        Value::Hole => text.push_str("<moved>"),
    }
}

/// An arena's tag, and per slot its mark with a live slot's payload.
type Slots<'value> = (i128, Vec<(i64, Option<&'value Value>)>);

/// An arena's tag and slots, when the value reads as one.
fn slots(domains: Domains, arena: &Datum) -> Option<Slots<'_>> {
    if arena.data != domains.arena {
        return None;
    }
    let field = |at: u32| arena.fields.get(at as usize);
    let (Some(Value::Fixed(_, tag)), Some(Value::List(marks)), Some(Value::List(values))) = (
        field(domains.tag),
        field(domains.marks),
        field(domains.values),
    ) else {
        return None;
    };
    let mut slots = Vec::with_capacity(marks.len());
    for (mark, value) in marks.iter().zip(values) {
        let (Value::Int(mark), Value::Datum(option)) = (mark, value) else {
            return None;
        };
        let payload = option.fields.first();
        if (*mark > 0) != payload.is_some() {
            return None;
        }
        slots.push((*mark, payload));
    }
    (marks.len() == values.len()).then_some((*tag, slots))
}

/// `0@2: "next"`, `1@3: vacant` or `2: retired` per slot, and a live link's ends after its generation.
fn shown_slots(
    program: &Program,
    slots: Vec<(i64, Option<&Value>)>,
    ends: Option<&[i64]>,
    text: &mut String,
) {
    for (slot, (mark, payload)) in slots.into_iter().enumerate() {
        if slot > 0 {
            text.push_str(", ");
        }
        let written = match (payload, ends) {
            (Some(payload), ends) => {
                write!(text, "{slot}@{mark}: ").expect("a String accepts every write");
                if let Some(ends) = ends {
                    write!(text, "{} -> {}: ", ends[2 * slot], ends[2 * slot + 1])
                        .expect("a String accepts every write");
                }
                debug(program, payload, text);
                Ok(())
            }
            (None, _) if mark < 0 => write!(text, "{slot}@{}: vacant", mark.unsigned_abs()),
            (None, _) => write!(text, "{slot}: retired"),
        };
        written.expect("a String accepts every write");
    }
}

/// spec/03's `Show` of an `Arena` or a `Graph` (ADR-0206): its tag and slots; false for any other value
/// or one whose representation does not read as a domain, which then shows as a struct.
fn domain(program: &Program, domains: Domains, datum: &Datum, text: &mut String) -> bool {
    if let Some((tag, slots)) = slots(domains, datum) {
        write!(text, "Arena(tag: {tag}, [").expect("a String accepts every write");
        shown_slots(program, slots, None, text);
        text.push_str("])");
        return true;
    }
    if datum.data != domains.graph {
        return false;
    }
    let field = |at: u32| datum.fields.get(at as usize);
    let (Some(Value::Datum(nodes)), Some(Value::Datum(links)), Some(Value::List(ends))) = (
        field(domains.nodes),
        field(domains.links),
        field(domains.ends),
    ) else {
        return false;
    };
    let Some(ends) = ends
        .iter()
        .map(|end| match end {
            Value::Int(end) => Some(*end),
            _ => None,
        })
        .collect::<Option<Vec<i64>>>()
    else {
        return false;
    };
    let (Some((tag, nodes)), Some((_, links))) = (slots(domains, nodes), slots(domains, links))
    else {
        return false;
    };
    if ends.len() != 2 * links.len() {
        return false;
    }
    write!(text, "Graph(tag: {tag}, nodes: [").expect("a String accepts every write");
    shown_slots(program, nodes, None, text);
    text.push_str("], links: [");
    shown_slots(program, links, Some(&ends), text);
    text.push_str("])");
    true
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

fn delimited<'value>(
    program: &Program,
    open: &str,
    close: &str,
    items: impl Iterator<Item = &'value Value>,
    labels: &[Rc<str>],
    text: &mut String,
) {
    text.push_str(open);
    for (index, item) in items.enumerate() {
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
