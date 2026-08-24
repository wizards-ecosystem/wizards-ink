use std::cell::RefCell;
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
}

impl Value {
    pub fn unit() -> Value {
        Value::Tuple(Rc::new(Vec::new()))
    }

    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(Rc::from(s.as_ref()))
    }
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

/// Map keys are Int, String, or Bool in v0.1 — hashable and totally ordered.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum MapKey {
    Int(i64),
    Str(String),
    Bool(bool),
}

impl MapKey {
    pub fn of(value: &Value) -> Option<MapKey> {
        match value {
            Value::Int(n) => Some(MapKey::Int(*n)),
            Value::Str(s) => Some(MapKey::Str(s.to_string())),
            Value::Bool(b) => Some(MapKey::Bool(*b)),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            MapKey::Int(n) => Value::Int(*n),
            MapKey::Str(s) => Value::str(s),
            MapKey::Bool(b) => Value::Bool(*b),
        }
    }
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
