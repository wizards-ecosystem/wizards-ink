use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Align, ExprId, FmtKind, FormatSpec};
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
    Struct(u32, Vec<MapKey>),
    Enum(u32, u32, Vec<MapKey>),
    /// Sorted, because map equality ignores insertion order and a key's hash
    /// must agree with its equality.
    Map(Vec<(MapKey, MapKey)>),
}

impl MapKey {
    pub fn of(value: &Value) -> Option<MapKey> {
        Some(match value {
            Value::Int(n) => MapKey::Int(*n),
            Value::Str(s) => MapKey::Str(s.to_string()),
            Value::Bool(b) => MapKey::Bool(*b),
            Value::Tuple(elems) => MapKey::Tuple(Self::all(elems)?),
            Value::List(elems) => MapKey::List(Self::all(elems)?),
            Value::Struct { id, fields } => MapKey::Struct(id.0, Self::all(fields)?),
            Value::Enum {
                id,
                variant,
                payload,
            } => MapKey::Enum(id.0, *variant, Self::all(payload)?),
            Value::Map(map) => {
                let mut entries: Vec<(MapKey, MapKey)> = map
                    .iter()
                    .map(|(k, v)| MapKey::of(&v.clone()).map(|v| (k.clone(), v)))
                    .collect::<Option<_>>()?;
                entries.sort();
                MapKey::Map(entries)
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
                for (k, v) in entries {
                    map.insert(k.clone(), v.to_value());
                }
                Value::Map(Rc::new(map))
            }
        }
    }

    fn values(keys: &[MapKey]) -> Vec<Value> {
        keys.iter().map(MapKey::to_value).collect()
    }
}

/// The total order `Ord` supplies: numeric for `Int`, IEEE totalOrder for
/// `Float` (so sorting is total and deterministic even with NaN), byte order
/// for `String`, lexicographic for products, and declaration order for enum
/// variants. Maps have no order — the checker rejects them.
pub fn compare_values(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => total_order(*x).cmp(&total_order(*y)),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Str(x), Value::Str(y)) => x.as_ref().cmp(y.as_ref()),
        (Value::Tuple(x), Value::Tuple(y)) | (Value::List(x), Value::List(y)) => compare_all(x, y),
        (Value::Struct { fields: x, .. }, Value::Struct { fields: y, .. }) => compare_all(x, y),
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
        ) => xv.cmp(yv).then_with(|| compare_all(xp, yp)),
        _ => Ordering::Equal,
    }
}

fn compare_all(xs: &[Value], ys: &[Value]) -> Ordering {
    for (x, y) in xs.iter().zip(ys) {
        let ordering = compare_values(x, y);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    xs.len().cmp(&ys.len())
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

/// Structural equality; Float follows IEEE (`NaN != NaN`, `-0.0 == 0.0`).
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Tuple(x), Value::Tuple(y)) | (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| values_equal(a, b))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|other| values_equal(v, other)))
        }
        (Value::Struct { id: xi, fields: xf }, Value::Struct { id: yi, fields: yf }) => {
            xi == yi && xf.iter().zip(yf.iter()).all(|(a, b)| values_equal(a, b))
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
        ) => xi == yi && xv == yv && xp.iter().zip(yp.iter()).all(|(a, b)| values_equal(a, b)),
        _ => false,
    }
}

/// Top-level text form: strings appear raw. Used by interpolation holes.
pub fn render_display(value: &Value, world: &World) -> String {
    match value {
        Value::Str(s) => s.to_string(),
        _ => render_debug(value, world),
    }
}

/// Nested text form: strings appear quoted. Used inside collections.
pub fn render_debug(value: &Value, world: &World) -> String {
    match value {
        Value::Int(n) => n.to_string(),
        Value::Float(f) => render_float(*f),
        Value::Bool(b) => b.to_string(),
        Value::Str(s) => format!("{:?}", s.as_ref()),
        Value::Tuple(elems) => {
            let inner: Vec<String> = elems.iter().map(|v| render_debug(v, world)).collect();
            format!("({})", inner.join(", "))
        }
        Value::List(elems) => {
            let inner: Vec<String> = elems.iter().map(|v| render_debug(v, world)).collect();
            format!("[{}]", inner.join(", "))
        }
        Value::Map(map) => {
            if map.is_empty() {
                return "[:]".to_string();
            }
            let inner: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        render_debug(&k.to_value(), world),
                        render_debug(v, world)
                    )
                })
                .collect();
            format!("[{}]", inner.join(", "))
        }
        Value::Struct { id, fields } => {
            let info = world.struct_info(*id);
            let inner: Vec<String> = info
                .fields
                .iter()
                .zip(fields.iter())
                .map(|((name, _), v)| format!("{name}: {}", render_debug(v, world)))
                .collect();
            format!("{}({})", info.name, inner.join(", "))
        }
        Value::Enum {
            id,
            variant,
            payload,
        } => {
            let name = &world.enum_info(*id).variants[*variant as usize].0;
            if payload.is_empty() {
                name.clone()
            } else {
                let inner: Vec<String> = payload.iter().map(|v| render_debug(v, world)).collect();
                format!("{name}({})", inner.join(", "))
            }
        }
        Value::Fn(id) => format!("fn {}", world.fn_info(*id).name),
        Value::Builtin(id) => format!("fn {}", world.builtin(*id).name),
        Value::StructCtor(id) => world.struct_info(*id).name.clone(),
        Value::VariantCtor(id, idx) => world.enum_info(*id).variants[*idx as usize].0.clone(),
        Value::Closure(_) => "fn(..)".to_string(),
        Value::Task(_) => "task".to_string(),
        Value::Chan(_) => "channel".to_string(),
    }
}

fn render_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".to_string()
    } else {
        format!("{f}")
    }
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
            let body = if shown.is_nan() {
                "NaN".to_string()
            } else {
                let magnitude = shown.abs();
                match (spec.kind, spec.precision) {
                    (Some(FmtKind::Scientific), Some(p)) => {
                        format!("{magnitude:.*e}", p as usize)
                    }
                    (Some(FmtKind::Scientific), None) => format!("{magnitude:e}"),
                    (_, Some(p)) => format!("{magnitude:.*}", p as usize),
                    (_, None) => render_float(magnitude),
                }
            };
            (format!("{body}{suffix}"), shown < 0.0, true)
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
    fn float_render() {
        assert_eq!(render_float(99.0), "99");
        assert_eq!(render_float(2.5), "2.5");
        assert_eq!(render_float(f64::NAN), "NaN");
        assert_eq!(render_float(f64::INFINITY), "inf");
    }
}
