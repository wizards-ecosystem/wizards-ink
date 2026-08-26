use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::ast::{Align, BinOp, ExprId, FmtKind, FormatSpec};
use crate::check::types::{BuiltinId, EnumId, FnId, ModuleId, StructId};
use crate::check::world::World;

#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Rc<str>),
    Tuple(Rc<Vec<Value>>),
    List(Rc<Vec<Value>>),
    Map(Rc<WzMap>),
    Set(Rc<WzSet>),
    Deque(Rc<VecDeque<Value>>),
    Struct {
        id: StructId,
        fields: Rc<Vec<Value>>,
    },
    Enum {
        id: EnumId,
        variant: u32,
        payload: Rc<Vec<Value>>,
    },
    Fn(FnId),
    Builtin(BuiltinId),
    StructCtor(StructId),
    VariantCtor(EnumId, u32),
    Closure(Rc<ClosureValue>),
    /// A handle to a green thread. The result outlives the thread, so the
    /// handle owns it: the scheduler's own slot is recycled the moment the
    /// thread retires.
    Task(Rc<RefCell<TaskResult>>),
    /// A channel is the one reference-semantic value in the language: it is
    /// how two green threads share anything at all.
    Chan(Rc<RefCell<ChanState>>),
}

pub(crate) fn checked_float(value: f64) -> Result<f64, ()> {
    value.is_finite().then_some(value).ok_or(())
}

pub(crate) fn float_binary(op: BinOp, a: f64, b: f64) -> Result<f64, &'static str> {
    use BinOp::*;

    if b == 0.0 {
        match op {
            Div => return Err("division by zero"),
            Rem => return Err("modulo by zero"),
            _ => {}
        }
    }
    let (value, symbol) = match op {
        Add => (a + b, "+"),
        Sub => (a - b, "-"),
        Mul => (a * b, "*"),
        Div => (a / b, "/"),
        Rem => (a % b, "%"),
        _ => unreachable!("only Float arithmetic reaches float_binary"),
    };
    checked_float(value).map_err(|()| match symbol {
        "+" => "Float overflow in `+`",
        "-" => "Float overflow in `-`",
        "*" => "Float overflow in `*`",
        "/" => "Float overflow in `/`",
        _ => "Float overflow in `%`",
    })
}

impl Value {
    pub fn unit() -> Value {
        Value::Tuple(Rc::new(Vec::new()))
    }

    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(Rc::from(s.as_ref()))
    }
}

/// What a `Task<T>` handle holds. `Running` names the scheduler's slot; once
/// the thread is done the slot is gone and the answer lives here.
#[derive(Debug)]
pub enum TaskResult {
    Running(u32),
    Done(Value),
    Cancelled,
}

#[derive(Debug)]
pub struct ChanState {
    pub capacity: usize,
    pub queue: std::collections::VecDeque<Value>,
    pub closed: bool,
    /// Threads parked in `send` and `receive`, by scheduler slot.
    pub senders: Vec<u32>,
    pub receivers: Vec<u32>,
}

#[derive(Debug)]
pub struct ClosureValue {
    pub module: ModuleId,
    pub expr: ExprId,
    pub captures: Vec<Capture>,
}

#[derive(Clone, Debug)]
pub enum Capture {
    /// Shared with the enclosing frame — non-escaping closures.
    Cell(Rc<RefCell<Value>>),
    /// An immutable copy taken at creation — escaping closures.
    Snapshot(Value),
}

impl Capture {
    pub fn read(&self) -> Value {
        match self {
            Capture::Cell(cell) => cell.borrow().clone(),
            Capture::Snapshot(value) => value.clone(),
        }
    }
}

/// A map key: any value of a `Hash` type, which is every type built without a
/// `Float` or a function ([check::traits]). The shape mirrors `Value`, so the
/// key's equality is the same structural equality `==` uses.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum MapKey {
    Int(i64),
    Str(String),
    Bool(bool),
    Tuple(Vec<MapKey>),
    List(Vec<MapKey>),
    Deque(Vec<MapKey>),
    Struct(u32, Vec<MapKey>),
    Enum(u32, u32, Vec<MapKey>),
    Map(MapAsKey),
    Set(SetAsKey),
}

/// A map used as a key.
///
/// Two maps are the same key when they hold the same entries, whatever order
/// they were built in — so equality, hashing and ordering all go through the
/// sorted form. The order they were built in is kept beside it, because reading
/// the key back gives a map and spec/03 guarantees a map remembers the order
/// its entries were inserted in. Rebuilding from the sorted form made the sort
/// observable: `[["b": 1, "a": 2]: 7]` came back as `[["a": 2, "b": 1]: 7]`.
#[derive(Clone, Debug)]
pub struct MapAsKey {
    sorted: Vec<(MapKey, MapKey)>,
    inserted: Vec<(MapKey, MapKey)>,
}

impl PartialEq for MapAsKey {
    fn eq(&self, other: &MapAsKey) -> bool {
        self.sorted == other.sorted
    }
}

impl Eq for MapAsKey {}

impl std::hash::Hash for MapAsKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.sorted.hash(state);
    }
}

impl PartialOrd for MapAsKey {
    fn partial_cmp(&self, other: &MapAsKey) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MapAsKey {
    fn cmp(&self, other: &MapAsKey) -> Ordering {
        self.sorted.cmp(&other.sorted)
    }
}

#[derive(Clone, Debug)]
pub struct SetAsKey {
    sorted: Vec<MapKey>,
    inserted: Vec<MapKey>,
}

impl PartialEq for SetAsKey {
    fn eq(&self, other: &SetAsKey) -> bool {
        self.sorted == other.sorted
    }
}

impl Eq for SetAsKey {}

impl std::hash::Hash for SetAsKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.sorted.hash(state);
    }
}

impl PartialOrd for SetAsKey {
    fn partial_cmp(&self, other: &SetAsKey) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SetAsKey {
    fn cmp(&self, other: &SetAsKey) -> Ordering {
        self.sorted.cmp(&other.sorted)
    }
}

impl MapKey {
    pub fn of(value: &Value) -> Option<MapKey> {
        Some(match value {
            Value::Int(n) => MapKey::Int(*n),
            Value::Str(s) => MapKey::Str(s.to_string()),
            Value::Bool(b) => MapKey::Bool(*b),
            Value::Tuple(elems) => MapKey::Tuple(Self::all(elems)?),
            Value::List(elems) => MapKey::List(Self::all(elems)?),
            Value::Deque(elems) => {
                MapKey::Deque(elems.iter().map(MapKey::of).collect::<Option<_>>()?)
            }
            Value::Struct { id, fields } => MapKey::Struct(id.0, Self::all(fields)?),
            Value::Enum {
                id,
                variant,
                payload,
            } => MapKey::Enum(id.0, *variant, Self::all(payload)?),
            Value::Map(map) => {
                let inserted: Vec<(MapKey, MapKey)> = map
                    .iter()
                    .map(|(k, v)| MapKey::of(&v.clone()).map(|v| (k.clone(), v)))
                    .collect::<Option<_>>()?;
                let mut sorted = inserted.clone();
                sorted.sort();
                MapKey::Map(MapAsKey { sorted, inserted })
            }
            Value::Set(set) => {
                let inserted: Vec<MapKey> = set.iter().cloned().collect();
                let mut sorted = inserted.clone();
                sorted.sort();
                MapKey::Set(SetAsKey { sorted, inserted })
            }
            Value::Float(_)
            | Value::Fn(_)
            | Value::Builtin(_)
            | Value::StructCtor(_)
            | Value::VariantCtor(..)
            | Value::Closure(_)
            | Value::Task(_)
            | Value::Chan(_) => return None,
        })
    }

    fn all(values: &[Value]) -> Option<Vec<MapKey>> {
        values.iter().map(MapKey::of).collect()
    }

    pub fn to_value(&self) -> Value {
        match self {
            MapKey::Int(n) => Value::Int(*n),
            MapKey::Str(s) => Value::str(s),
            MapKey::Bool(b) => Value::Bool(*b),
            MapKey::Tuple(elems) => Value::Tuple(Rc::new(Self::values(elems))),
            MapKey::List(elems) => Value::List(Rc::new(Self::values(elems))),
            MapKey::Deque(elems) => Value::Deque(Rc::new(Self::values(elems).into())),
            MapKey::Struct(id, fields) => Value::Struct {
                id: StructId(*id),
                fields: Rc::new(Self::values(fields)),
            },
            MapKey::Enum(id, variant, payload) => Value::Enum {
                id: EnumId(*id),
                variant: *variant,
                payload: Rc::new(Self::values(payload)),
            },
            MapKey::Map(entries) => {
                let mut map = WzMap::default();
                for (k, v) in &entries.inserted {
                    map.insert(k.clone(), v.to_value());
                }
                Value::Map(Rc::new(map))
            }
            MapKey::Set(elements) => {
                let mut set = WzSet::default();
                for element in &elements.inserted {
                    set.insert(element.clone());
                }
                Value::Set(Rc::new(set))
            }
        }
    }

    fn values(keys: &[MapKey]) -> Vec<Value> {
        keys.iter().map(MapKey::to_value).collect()
    }
}

/// The total order `Ord` supplies: numeric for `Int`, IEEE totalOrder for
/// finite `Float`, byte order
/// for `String`, lexicographic for products, and declaration order for enum
/// variants. Maps have no order — the checker rejects them.
pub fn compare_values(a: &Value, b: &Value) -> Ordering {
    // Depth-first, left to right, first difference wins — the same order the
    // recursive form had, on an explicit stack so a deep value cannot end the
    // process. `Lengths` is what `compare_all` did after its loop: two
    // sequences that agree elementwise are ordered by how many elements they
    // have, and that comparison happens *after* the elements, so it is pushed
    // first.
    enum Step<'v> {
        Pair(&'v Value, &'v Value),
        Lengths(usize, usize),
    }
    /// Reversed, because a stack pops backwards and the leftmost difference is
    /// the one that decides.
    fn push_sequence<'v>(work: &mut Vec<Step<'v>>, xs: &'v [Value], ys: &'v [Value]) {
        work.push(Step::Lengths(xs.len(), ys.len()));
        for (x, y) in xs.iter().zip(ys).rev() {
            work.push(Step::Pair(x, y));
        }
    }
    let mut work = vec![Step::Pair(a, b)];
    while let Some(step) = work.pop() {
        let ordering = match step {
            Step::Lengths(x, y) => x.cmp(&y),
            Step::Pair(a, b) => match (a, b) {
                (Value::Int(x), Value::Int(y)) => x.cmp(y),
                (Value::Float(x), Value::Float(y)) => total_order(*x).cmp(&total_order(*y)),
                (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
                (Value::Str(x), Value::Str(y)) => x.as_ref().cmp(y.as_ref()),
                (Value::Tuple(x), Value::Tuple(y))
                | (Value::List(x), Value::List(y))
                | (Value::Struct { fields: x, .. }, Value::Struct { fields: y, .. }) => {
                    push_sequence(&mut work, x, y);
                    Ordering::Equal
                }
                (Value::Deque(x), Value::Deque(y)) => {
                    work.push(Step::Lengths(x.len(), y.len()));
                    for (x, y) in x.iter().zip(y.iter()).rev() {
                        work.push(Step::Pair(x, y));
                    }
                    Ordering::Equal
                }
                (
                    Value::Enum {
                        variant: xv,
                        payload: xp,
                        ..
                    },
                    Value::Enum {
                        variant: yv,
                        payload: yp,
                        ..
                    },
                ) => {
                    let by_variant = xv.cmp(yv);
                    if by_variant == Ordering::Equal {
                        push_sequence(&mut work, xp, yp);
                    }
                    by_variant
                }
                _ => Ordering::Equal,
            },
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// IEEE 754 totalOrder as a monotonic integer key: negatives reverse, and
/// `-0.0` sorts below `+0.0`.
fn total_order(f: f64) -> i64 {
    let bits = f.to_bits() as i64;
    bits ^ (((bits >> 63) as u64 >> 1) as i64)
}

/// Insertion-ordered map: updating a key keeps its position; removing and
/// reinserting moves it to the end (spec 03, guaranteed on every backend).
#[derive(Clone, Debug, Default)]
pub struct WzMap {
    entries: Vec<(MapKey, Value)>,
    index: HashMap<MapKey, usize>,
}

impl WzMap {
    pub fn get(&self, key: &MapKey) -> Option<&Value> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    /// The value in place, which is what taking one out of a place needs:
    /// rewriting a key's value keeps its position, and this cannot move it.
    pub fn get_mut(&mut self, key: &MapKey) -> Option<&mut Value> {
        let i = *self.index.get(key)?;
        Some(&mut self.entries[i].1)
    }

    pub fn insert(&mut self, key: MapKey, value: Value) {
        match self.index.get(&key) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }

    pub fn remove(&mut self, key: &MapKey) -> Option<Value> {
        let i = self.index.remove(key)?;
        let (_, value) = self.entries.remove(i);
        for idx in self.index.values_mut() {
            if *idx > i {
                *idx -= 1;
            }
        }
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &MapKey) -> bool {
        self.index.contains_key(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = &(MapKey, Value)> {
        self.entries.iter()
    }
}

/// Insertion-ordered hash set. Removing and reinserting an element moves it
/// to the end, the same observable rule as Map.
#[derive(Clone, Debug, Default)]
pub struct WzSet {
    entries: Vec<MapKey>,
    index: HashSet<MapKey>,
}

impl WzSet {
    pub fn insert(&mut self, value: MapKey) -> bool {
        if !self.index.insert(value.clone()) {
            return false;
        }
        self.entries.push(value);
        true
    }

    pub fn remove(&mut self, value: &MapKey) -> bool {
        if !self.index.remove(value) {
            return false;
        }
        let at = self
            .entries
            .iter()
            .position(|entry| entry == value)
            .expect("set index and entries agree");
        self.entries.remove(at);
        true
    }

    pub fn contains(&self, value: &MapKey) -> bool {
        self.index.contains(value)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &MapKey> {
        self.entries.iter()
    }
}

/// Structural equality; Float follows IEEE (`-0.0 == 0.0`).
///
/// Iterative, like [compare_values] and [render_debug]. A value nests as deep
/// as the program that built it, and nothing bounds that: a hundred thousand
/// `Cons` cells build fine, and comparing two of them walked the Rust stack off
/// its end — a process abort with no Wizzy panic and no diagnostic. Building a
/// value you cannot then compare or print is not a language.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    let mut work = vec![(a, b)];
    while let Some((a, b)) = work.pop() {
        let same = match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::Str(x), Value::Str(y)) => x == y,
            (Value::Tuple(x), Value::Tuple(y)) | (Value::List(x), Value::List(y)) => {
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()));
                    true
                }
            }
            (Value::Deque(x), Value::Deque(y)) => {
                x.len() == y.len() && {
                    work.extend(x.iter().zip(y.iter()));
                    true
                }
            }
            (Value::Map(x), Value::Map(y)) => {
                x.len() == y.len()
                    && x.iter().all(|(k, v)| match y.get(k) {
                        Some(other) => {
                            work.push((v, other));
                            true
                        }
                        None => false,
                    })
            }
            (Value::Set(x), Value::Set(y)) => {
                x.len() == y.len() && x.iter().all(|element| y.contains(element))
            }
            (Value::Struct { id: xi, fields: xf }, Value::Struct { id: yi, fields: yf }) => {
                xi == yi && xf.len() == yf.len() && {
                    work.extend(xf.iter().zip(yf.iter()));
                    true
                }
            }
            (
                Value::Enum {
                    id: xi,
                    variant: xv,
                    payload: xp,
                },
                Value::Enum {
                    id: yi,
                    variant: yv,
                    payload: yp,
                },
            ) => {
                xi == yi && xv == yv && xp.len() == yp.len() && {
                    work.extend(xp.iter().zip(yp.iter()));
                    true
                }
            }
            _ => false,
        };
        if !same {
            return false;
        }
    }
    true
}

/// Top-level text form: strings appear raw. Used by interpolation holes.
pub fn render_display(value: &Value, world: &World) -> String {
    match value {
        Value::Str(s) => s.to_string(),
        _ => render_debug(value, world),
    }
}

/// Nested text form: strings appear quoted. Used inside collections.
///
/// Iterative for the reason [values_equal] is: a value nests as deep as the
/// program that built it, and printing one a hundred thousand deep walked the
/// Rust stack off its end.
pub fn render_debug(value: &Value, world: &World) -> String {
    // Everything still to write, innermost last. A composite value expands into
    // its own punctuation and its children, which is what the recursive form's
    // `format!` did — the pieces are just named now instead of nested.
    enum Piece<'v> {
        Value(&'v Value),
        Owned(String),
        Text(&'static str),
    }
    /// `count` items separated by `", "`, pushed so they come back out in the
    /// order they were written — a stack pops backwards.
    fn push_commas<'v>(
        work: &mut Vec<Piece<'v>>,
        count: usize,
        mut push: impl FnMut(&mut Vec<Piece<'v>>, usize),
    ) {
        for index in (0..count).rev() {
            push(work, index);
            if index > 0 {
                work.push(Piece::Text(", "));
            }
        }
    }
    let mut out = String::new();
    let mut work = vec![Piece::Value(value)];
    while let Some(piece) = work.pop() {
        let value = match piece {
            Piece::Text(text) => {
                out.push_str(text);
                continue;
            }
            Piece::Owned(text) => {
                out.push_str(&text);
                continue;
            }
            Piece::Value(value) => value,
        };
        match value {
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Float(f) => out.push_str(&render_float(*f)),
            Value::Bool(b) => out.push_str(&b.to_string()),
            Value::Str(s) => out.push_str(&format!("{:?}", s.as_ref())),
            Value::Tuple(elems) => {
                work.push(Piece::Text(")"));
                push_commas(&mut work, elems.len(), |work, index| {
                    work.push(Piece::Value(&elems[index]))
                });
                work.push(Piece::Text("("));
            }
            Value::List(elems) => {
                work.push(Piece::Text("]"));
                push_commas(&mut work, elems.len(), |work, index| {
                    work.push(Piece::Value(&elems[index]))
                });
                work.push(Piece::Text("["));
            }
            Value::Map(map) => {
                if map.is_empty() {
                    out.push_str("[:]");
                    continue;
                }
                let entries: Vec<&(MapKey, Value)> = map.iter().collect();
                work.push(Piece::Text("]"));
                push_commas(&mut work, entries.len(), |work, index| {
                    let (key, entry) = entries[index];
                    work.push(Piece::Value(entry));
                    work.push(Piece::Text(": "));
                    // A key becomes a `Value` only when it is asked for, and
                    // then it owns itself — so it is rendered here rather than
                    // pushed as a borrow of something about to be dropped. A
                    // key is a scalar or a shallow product, never a deep one.
                    work.push(Piece::Owned(render_debug(&key.to_value(), world)));
                });
                work.push(Piece::Text("["));
            }
            Value::Set(set) => {
                work.push(Piece::Text("])"));
                let elements: Vec<&MapKey> = set.iter().collect();
                push_commas(&mut work, elements.len(), |work, index| {
                    work.push(Piece::Owned(render_debug(
                        &elements[index].to_value(),
                        world,
                    )))
                });
                work.push(Piece::Text("Set(["));
            }
            Value::Deque(deque) => {
                work.push(Piece::Text("])"));
                push_commas(&mut work, deque.len(), |work, index| {
                    work.push(Piece::Value(&deque[index]))
                });
                work.push(Piece::Text("Deque(["));
            }
            Value::Struct { id, fields } => {
                let info = world.struct_info(*id);
                work.push(Piece::Text(")"));
                push_commas(&mut work, fields.len().min(info.fields.len()), |work, i| {
                    work.push(Piece::Value(&fields[i]));
                    work.push(Piece::Owned(format!("{}: ", info.fields[i].0)));
                });
                work.push(Piece::Owned(format!("{}(", info.name)));
            }
            Value::Enum {
                id,
                variant,
                payload,
            } => {
                let name = &world.enum_info(*id).variants[*variant as usize].0;
                if payload.is_empty() {
                    out.push_str(name);
                } else {
                    work.push(Piece::Text(")"));
                    push_commas(&mut work, payload.len(), |work, index| {
                        work.push(Piece::Value(&payload[index]))
                    });
                    work.push(Piece::Owned(format!("{name}(")));
                }
            }
            Value::Fn(id) => out.push_str(&format!("fn {}", world.fn_info(*id).name)),
            Value::Builtin(id) => out.push_str(&format!("fn {}", world.builtin(*id).name)),
            Value::StructCtor(id) => out.push_str(&world.struct_info(*id).name),
            Value::VariantCtor(id, idx) => {
                out.push_str(&world.enum_info(*id).variants[*idx as usize].0)
            }
            Value::Closure(_) => out.push_str("fn(..)"),
            Value::Task(_) => out.push_str("task"),
            Value::Chan(_) => out.push_str("channel"),
        }
    }
    out
}

/// A `Float`, shown so that it cannot be mistaken for an `Int`.
///
/// `Int` and `Float` never mix implicitly ([spec/03](../../../../docs/spec/03-types.md)),
/// so a language that prints `2.0` as `2` prints two different types the same
/// way — and the reader of the output has no way to tell which they are looking
/// at. A finite `Float` always carries a point or an exponent.
///
/// Rust's `Debug` for `f64` is that shape and its `Display` is not: it keeps
/// the point on an integral value, and switches to an exponent rather than
/// writing the three hundred digits `1e300` used to print.
fn render_float(f: f64) -> String {
    debug_assert!(f.is_finite(), "non-finite Float reached Show");
    format!("{f:?}")
}

/// Applies a `{expr:spec}` format spec — `[align][sign][0][width][,][.prec][type]`.
pub fn format_value(value: &Value, spec: &FormatSpec, world: &World) -> String {
    let (mut core, negative, numeric) = match value {
        Value::Int(n) => {
            let magnitude = n.unsigned_abs();
            let digits = match spec.kind {
                Some(FmtKind::HexLower) => format!("{magnitude:x}"),
                Some(FmtKind::HexUpper) => format!("{magnitude:X}"),
                Some(FmtKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, *n < 0, true)
        }
        Value::Float(f) => {
            let (shown, suffix) = match spec.kind {
                Some(FmtKind::Percent) => (f * 100.0, "%"),
                _ => (*f, ""),
            };
            let magnitude = shown.abs();
            let body = match (spec.kind, spec.precision) {
                (Some(FmtKind::Scientific), Some(p)) => {
                    format!("{magnitude:.*e}", p as usize)
                }
                (Some(FmtKind::Scientific), None) => format!("{magnitude:e}"),
                (_, Some(p)) => format!("{magnitude:.*}", p as usize),
                (_, None) if magnitude.is_finite() => render_float(magnitude),
                (_, None) => magnitude.to_string(),
            };
            // `-0.0 < 0.0` is false, so the sign was dropped under a precision
            // spec and kept without one: `{nz:.1}` printed `0.0` where `{nz}`
            // printed `-0`. The sign bit is what says which it is.
            (format!("{body}{suffix}"), shown.is_sign_negative(), true)
        }
        other => (render_display(other, world), false, false),
    };

    if spec.comma && numeric {
        core = group_thousands(&core);
    }
    let sign = if negative {
        "-"
    } else if spec.plus && numeric {
        "+"
    } else {
        ""
    };

    let width = spec.width.unwrap_or(0) as usize;
    let content_len = sign.chars().count() + core.chars().count();
    if spec.zero && numeric && width > content_len {
        let zeros = "0".repeat(width - content_len);
        return format!("{sign}{zeros}{core}");
    }

    let text = format!("{sign}{core}");
    let len = text.chars().count();
    if width <= len {
        return text;
    }
    let pad = width - len;
    let align = spec
        .align
        .unwrap_or(if numeric { Align::Right } else { Align::Left });
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

/// Inserts `,` every three digits of the integer part.
fn group_thousands(core: &str) -> String {
    let (int_part, rest) = match core.find('.') {
        Some(i) => core.split_at(i),
        None => (core, ""),
    };
    let digits: Vec<char> = int_part.chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*c);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> FormatSpec {
        FormatSpec::default()
    }

    #[test]
    fn formats() {
        let world = World::new();
        let f = |v: &Value, s: FormatSpec| format_value(v, &s, &world);

        assert_eq!(
            f(
                &Value::Int(3),
                FormatSpec {
                    width: Some(5),
                    ..spec()
                }
            ),
            "    3"
        );
        assert_eq!(
            f(
                &Value::Int(3),
                FormatSpec {
                    zero: true,
                    width: Some(3),
                    ..spec()
                }
            ),
            "003"
        );
        assert_eq!(
            f(
                &Value::Int(-3),
                FormatSpec {
                    zero: true,
                    width: Some(4),
                    ..spec()
                }
            ),
            "-003"
        );
        assert_eq!(
            f(
                &Value::Int(1234567),
                FormatSpec {
                    comma: true,
                    ..spec()
                }
            ),
            "1,234,567"
        );
        assert_eq!(
            f(
                &Value::Float(19.994),
                FormatSpec {
                    precision: Some(2),
                    ..spec()
                }
            ),
            "19.99"
        );
        assert_eq!(
            f(
                &Value::Float(0.253),
                FormatSpec {
                    precision: Some(1),
                    kind: Some(FmtKind::Percent),
                    ..spec()
                }
            ),
            "25.3%"
        );
        assert_eq!(
            f(
                &Value::Int(255),
                FormatSpec {
                    kind: Some(FmtKind::HexLower),
                    ..spec()
                }
            ),
            "ff"
        );
        assert_eq!(
            f(
                &Value::str("wzi"),
                FormatSpec {
                    width: Some(6),
                    ..spec()
                }
            ),
            "wzi   "
        );
        assert_eq!(
            f(
                &Value::str("wzi"),
                FormatSpec {
                    align: Some(Align::Center),
                    width: Some(7),
                    ..spec()
                }
            ),
            "  wzi  "
        );
        assert_eq!(
            f(
                &Value::Int(7),
                FormatSpec {
                    plus: true,
                    ..spec()
                }
            ),
            "+7"
        );
    }

    #[test]
    fn map_insertion_order() {
        let mut m = WzMap::default();
        m.insert(MapKey::Str("a".into()), Value::Int(1));
        m.insert(MapKey::Str("b".into()), Value::Int(2));
        m.insert(MapKey::Str("a".into()), Value::Int(9));
        let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, vec![MapKey::Str("a".into()), MapKey::Str("b".into())]);
        m.remove(&MapKey::Str("a".into()));
        m.insert(MapKey::Str("a".into()), Value::Int(3));
        let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, vec![MapKey::Str("b".into()), MapKey::Str("a".into())]);
    }

    #[test]
    fn set_insertion_order_and_equality_are_distinct() {
        let mut left = WzSet::default();
        left.insert(MapKey::Int(2));
        left.insert(MapKey::Int(1));
        left.insert(MapKey::Int(2));
        assert_eq!(
            left.iter().cloned().collect::<Vec<_>>(),
            vec![MapKey::Int(2), MapKey::Int(1)]
        );

        let mut right = WzSet::default();
        right.insert(MapKey::Int(1));
        right.insert(MapKey::Int(2));
        assert!(values_equal(
            &Value::Set(Rc::new(left)),
            &Value::Set(Rc::new(right))
        ));
    }

    #[test]
    fn float_render() {
        // A `Float` never prints as an `Int` would. The two never mix
        // implicitly, so a reader of the output has nothing else to go on.
        assert_eq!(render_float(99.0), "99.0");
        assert_eq!(render_float(-0.0), "-0.0");
        assert_eq!(render_float(2.5), "2.5");
        // And an exponent rather than three hundred digits.
        assert_eq!(render_float(1e300), "1e300");
        assert_eq!(render_float(5e-324), "5e-324");
    }
}
