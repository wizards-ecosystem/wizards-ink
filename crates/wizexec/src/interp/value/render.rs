use std::fmt::Write as _;

use crate::interp::key::{KeyRef, KeyView};
use wizir::expr::{Align, FmtKind, FormatSpec};
use wizir::ids::{EnumId, StructId};
use wizir::numeric::Exact;
use wizir::prelude::DENIAL;
use wizir::run_world::RunWorld;

use super::{MapKey, Value, compare_values};

enum Piece<'value> {
    Value(&'value Value),
    Key(KeyRef<'value>),
    Owned(String),
    Text(&'static str),
}

struct Rendering<'world, 'value> {
    world: &'world RunWorld,
    text: String,
    work: Vec<Piece<'value>>,
}

impl<'value> Rendering<'_, 'value> {
    fn push_quoted(&mut self, text: &str) {
        write!(self.text, "{text:?}").expect("a String accepts every write");
    }

    fn render_key(&mut self, key: KeyRef<'value>) {
        let work = &mut self.work;
        match key.view() {
            KeyView::Int(value) => self.text.push_str(&value.to_string()),
            KeyView::Fixed(value) => self.text.push_str(&value.to_string()),
            KeyView::Str(value) => self.push_quoted(value),
            KeyView::Bytes(value) => self.text.push_str(&value.to_string()),
            KeyView::Bool(value) => self.text.push_str(&value.to_string()),
            KeyView::Tuple(items) => push_keys(work, "(", ")", key, items),
            KeyView::List(items) => push_keys(work, "[", "]", key, items),
            KeyView::Deque(items) => push_keys(work, "Deque([", "])", key, items),
            KeyView::Struct(..) if push_domain(self.world, work, Source::Key(key)) => {}
            KeyView::Struct(id, fields) => {
                self.push_struct(StructId(id), fields.len(), |index| {
                    Piece::Key(key.child(fields[index]))
                });
            }
            KeyView::Enum(id, variant, payload) => {
                self.push_variant(EnumId(id), variant, payload.len(), |index| {
                    Piece::Key(key.child(payload[index]))
                });
            }
            KeyView::Map(entries) => {
                if entries.is_empty() {
                    self.text.push_str("[:]");
                    return;
                }
                push_delimited(work, Piece::Text("["), "]", entries.len(), |work, index| {
                    let (entry_key, value) = entries[index];
                    work.push(Piece::Key(key.child(value)));
                    work.push(Piece::Text(": "));
                    work.push(Piece::Key(key.child(entry_key)));
                });
            }
            KeyView::Set(items) => push_keys(work, "Set([", "])", key, items),
        }
    }

    fn push_struct(
        &mut self,
        id: StructId,
        count: usize,
        element: impl Fn(usize) -> Piece<'value>,
    ) {
        let info = self.world.struct_info(id);
        let open = Piece::Owned(format!("{}(", info.name));
        let count = count.min(info.fields.len());
        push_delimited(&mut self.work, open, ")", count, |work, index| {
            work.push(element(index));
            work.push(Piece::Owned(format!("{}: ", info.fields[index])));
        });
    }

    fn push_variant(
        &mut self,
        id: EnumId,
        variant: u32,
        count: usize,
        element: impl Fn(usize) -> Piece<'value>,
    ) {
        let info = self.world.enum_info(id);
        let name = &info.variants[variant as usize];
        let labels = info.variant_labels(variant);
        if count == 0 {
            self.text.push_str(name);
            return;
        }
        let open = Piece::Owned(format!("{name}("));
        push_delimited(&mut self.work, open, ")", count, |work, index| {
            work.push(element(index));
            if let Some(label) = labels.get(index) {
                work.push(Piece::Owned(format!("{label}: ")));
            }
        });
    }

    fn push_denial(&mut self, required: &Value, granted: &Value) {
        let (Value::Str(required), Value::Str(granted)) = (required, granted) else {
            unreachable!("a checked Denial")
        };
        self.text
            .push_str("the capability you hold does not include ");
        self.text.push_str(required.as_str());
        self.text.push_str("; it holds ");
        self.text.push_str(granted.as_str());
    }

    fn render_value(&mut self, value: &'value Value) {
        let world = self.world;
        let work = &mut self.work;
        match value {
            Value::Int(_) | Value::Float(_) | Value::Fixed(_) | Value::Raw(_) | Value::Bool(_) => {
                self.text.push_str(&scalar_text(value));
            }
            Value::Unit => self.text.push_str("()"),
            Value::Str(text) => self.push_quoted(text.as_ref()),
            Value::Bytes(bytes) => self.text.push_str(&bytes.to_string()),
            Value::Tuple(elements) => push_values(work, "(", ")", elements),
            Value::List(elements) if elements.flat().is_some() => {
                push_delimited(
                    work,
                    Piece::Text("["),
                    "]",
                    elements.len(),
                    |work, index| {
                        let element = elements.get(index).expect("a rendered position");
                        work.push(Piece::Owned(scalar_text(&element)));
                    },
                );
            }
            Value::List(elements) => push_values(work, "[", "]", elements.general()),
            Value::Map(map) => {
                if map.is_empty() {
                    self.text.push_str("[:]");
                    return;
                }
                let entries: Vec<&(MapKey, Value)> = map.iter().collect();
                push_delimited(work, Piece::Text("["), "]", entries.len(), |work, index| {
                    let (key, entry) = entries[index];
                    work.push(Piece::Value(entry));
                    work.push(Piece::Text(": "));
                    work.push(Piece::Key(key.root_ref()));
                });
            }
            Value::Set(set) => {
                let elements: Vec<&MapKey> = set.iter().collect();
                let open = Piece::Text("Set([");
                push_delimited(work, open, "])", elements.len(), |work, index| {
                    work.push(Piece::Key(elements[index].root_ref()));
                });
            }
            // A heap's only observable order is the order things leave it in ([ADR-0094]).
            Value::Heap(values) => {
                let mut ordered: Vec<&Value> = values.iter().collect();
                ordered.sort_by(|left, right| compare_values(world.desc, left, right));
                let open = Piece::Text("Heap([");
                push_delimited(work, open, "])", ordered.len(), |work, index| {
                    work.push(Piece::Value(ordered[index]));
                });
            }
            Value::Deque(deque) => {
                let open = Piece::Text("Deque([");
                push_delimited(work, open, "])", deque.len(), |work, index| {
                    work.push(Piece::Value(&deque[index]));
                });
            }
            Value::Struct(fields) if fields.id() == DENIAL.0 => {
                self.push_denial(&fields[1], &fields[2]);
            }
            Value::Struct(_) if push_domain(world, work, Source::Value(value)) => {}
            Value::Struct(fields) => {
                self.push_struct(StructId(fields.id()), fields.len(), |index| {
                    Piece::Value(&fields[index])
                });
            }
            Value::Enum(payload) => {
                self.push_variant(
                    EnumId(payload.id()),
                    payload.variant(),
                    payload.len(),
                    |index| Piece::Value(&payload[index]),
                );
            }
            Value::Fn(value) => {
                self.text.push_str("fn ");
                self.text.push_str(
                    &world
                        .fn_info(world.fn_id(value.module, value.site, value.instance))
                        .name,
                );
            }
            Value::Builtin(id) => {
                self.text.push_str("fn ");
                self.text.push_str(&wizir::language::function(*id).name);
            }
            Value::StructCtor(id) => self.text.push_str(&world.struct_info(*id).name),
            Value::VariantCtor(id, variant) => self
                .text
                .push_str(&world.enum_info(*id).variants[*variant as usize]),
            Value::Closure(_) | Value::Callback(_) => self.text.push_str("fn(..)"),
            Value::Task(_) => self.text.push_str("task"),
            Value::Chan(_) => self.text.push_str("channel"),
            Value::Fault(_) => self.text.push_str("fault"),
            Value::Host(handle) => self.text.push_str(&world.struct_info(handle.id()).name),
            Value::Secret(_) => self.text.push_str("<redacted>"),
        }
    }
}

/// A part of a value being shown, whether it is held as a value or inside a map key.
#[derive(Clone, Copy)]
enum Source<'value> {
    Value(&'value Value),
    Key(KeyRef<'value>),
}

impl<'value> Source<'value> {
    fn piece(self) -> Piece<'value> {
        match self {
            Self::Value(value) => Piece::Value(value),
            Self::Key(key) => Piece::Key(key),
        }
    }

    fn fields(self) -> Option<(StructId, Vec<Self>)> {
        match self {
            Self::Value(Value::Struct(fields)) => Some((
                StructId(fields.id()),
                fields.iter().map(Self::Value).collect(),
            )),
            Self::Key(key) => match key.view() {
                KeyView::Struct(id, fields) => Some((
                    StructId(id),
                    fields
                        .iter()
                        .map(|&field| Self::Key(key.child(field)))
                        .collect(),
                )),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }

    fn items(self) -> Option<Vec<Self>> {
        match self {
            Self::Value(Value::List(items)) if items.flat().is_none() || items.is_empty() => {
                Some(items.general().iter().map(Self::Value).collect())
            }
            Self::Key(key) => match key.view() {
                KeyView::List(items) => Some(
                    items
                        .iter()
                        .map(|&item| Self::Key(key.child(item)))
                        .collect(),
                ),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }

    fn ints(self) -> Option<Vec<i64>> {
        match self {
            Self::Value(Value::List(items)) => items
                .iter()
                .map(|item| match *item {
                    Value::Int(value) => Some(value),
                    _ => None,
                })
                .collect(),
            Self::Key(key) => match key.view() {
                KeyView::List(items) => items
                    .iter()
                    .map(|&item| match key.child(item).view() {
                        KeyView::Int(value) => Some(value),
                        _ => None,
                    })
                    .collect(),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }

    fn fixed(self) -> Option<String> {
        match self {
            Self::Value(Value::Fixed(value)) => Some(value.to_string()),
            Self::Key(key) => match key.view() {
                KeyView::Fixed(value) => Some(value.to_string()),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }

    /// The parts of an enum value's variant.
    fn parts(self) -> Option<Vec<Self>> {
        match self {
            Self::Value(Value::Enum(payload)) => Some(payload.iter().map(Self::Value).collect()),
            Self::Key(key) => match key.view() {
                KeyView::Enum(_, _, parts) => Some(
                    parts
                        .iter()
                        .map(|&part| Self::Key(key.child(part)))
                        .collect(),
                ),
                _ => None,
            },
            Self::Value(_) => None,
        }
    }
}

/// An arena's tag and slots: per slot its mark, the generation while live, minus it while vacant
/// and 0 once retired, with a live slot's payload.
struct Slots<'value> {
    tag: String,
    marks: Vec<i64>,
    payloads: Vec<Option<Source<'value>>>,
}

fn named<'value>(
    world: &RunWorld,
    id: StructId,
    fields: &[Source<'value>],
    name: &str,
) -> Option<Source<'value>> {
    let at = world
        .struct_info(id)
        .fields
        .iter()
        .position(|field| field == name)?;
    fields.get(at).copied()
}

fn arena_slots<'value>(
    world: &RunWorld,
    arena: StructId,
    source: Source<'value>,
) -> Option<Slots<'value>> {
    let (id, fields) = source.fields()?;
    if id != arena {
        return None;
    }
    let marks = named(world, id, &fields, "marks")?.ints()?;
    let payloads = named(world, id, &fields, "values")?
        .items()?
        .into_iter()
        .map(|item| match item.parts()?.as_slice() {
            [] => Some(None),
            [part] => Some(Some(*part)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let consistent = marks.len() == payloads.len()
        && marks
            .iter()
            .zip(&payloads)
            .all(|(mark, payload)| (*mark > 0) == payload.is_some());
    consistent.then_some(Slots {
        tag: named(world, id, &fields, "tag")?.fixed()?,
        marks,
        payloads,
    })
}

/// `0@2: "next"`, `1@3: vacant` or `2: retired` per slot, and a live link's ends after its generation.
fn push_slots<'value>(work: &mut Vec<Piece<'value>>, slots: Slots<'value>, ends: Option<&[i64]>) {
    let Slots {
        marks, payloads, ..
    } = slots;
    for (slot, (mark, payload)) in marks.into_iter().zip(payloads).enumerate().rev() {
        if let Some(payload) = payload {
            work.push(payload.piece());
            let joined = ends.map_or_else(String::new, |ends| {
                format!("{} -> {}: ", ends[2 * slot], ends[2 * slot + 1])
            });
            work.push(Piece::Owned(format!("{slot}@{mark}: {joined}")));
        } else if mark < 0 {
            work.push(Piece::Owned(format!(
                "{slot}@{}: vacant",
                mark.unsigned_abs()
            )));
        } else {
            work.push(Piece::Owned(format!("{slot}: retired")));
        }
        if slot > 0 {
            work.push(Piece::Text(", "));
        }
    }
}

/// Pushes an `Arena` or a `Graph` as its tag and slots ([ADR-0206]); false for any other value, or
/// for a representation that does not read as a domain, which then shows as a struct.
fn push_domain<'value>(
    world: &RunWorld,
    work: &mut Vec<Piece<'value>>,
    source: Source<'value>,
) -> bool {
    let Some(domains) = world.domains else {
        return false;
    };
    if let Some(slots) = arena_slots(world, domains.arena, source) {
        work.push(Piece::Text("])"));
        let open = format!("Arena(tag: {}, [", slots.tag);
        push_slots(work, slots, None);
        work.push(Piece::Owned(open));
        return true;
    }
    let Some((id, fields)) = source.fields().filter(|(id, _)| *id == domains.graph) else {
        return false;
    };
    let part = |name| named(world, id, &fields, name);
    let (Some(nodes), Some(links), Some(ends)) = (
        part("nodes").and_then(|nodes| arena_slots(world, domains.arena, nodes)),
        part("links").and_then(|links| arena_slots(world, domains.arena, links)),
        part("ends").and_then(Source::ints),
    ) else {
        return false;
    };
    if ends.len() != 2 * links.marks.len() {
        return false;
    }
    work.push(Piece::Text("])"));
    push_slots(work, links, Some(&ends));
    work.push(Piece::Text("], links: ["));
    let open = format!("Graph(tag: {}, nodes: [", nodes.tag);
    push_slots(work, nodes, None);
    work.push(Piece::Owned(open));
    true
}

/// The text of a `{expr:spec}` hole, with spec `[align][sign][0][width][,][.prec][type]`.
pub fn format_value(value: &Value, spec: &FormatSpec, world: &RunWorld) -> String {
    let input = match value {
        Value::Int(_) | Value::Fixed(_) => {
            FormatInput::Integer(value.as_integer().expect("an integer").exact())
        }
        Value::Float(float) => FormatInput::Float(*float),
        other => FormatInput::Text(render_display(other, world)),
    };
    format_input(input, spec)
}

pub(crate) enum FormatInput {
    Integer(Exact),
    Float(f64),
    Text(String),
}

pub(crate) fn format_input(input: FormatInput, spec: &FormatSpec) -> String {
    let (mut core, suffix, negative, numeric) = match input {
        FormatInput::Integer(exact) => {
            let magnitude = exact.magnitude();
            let digits = match spec.kind {
                Some(FmtKind::HexLower) => format!("{magnitude:x}"),
                Some(FmtKind::HexUpper) => format!("{magnitude:X}"),
                Some(FmtKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, "", exact.is_negative(), true)
        }
        FormatInput::Float(float) => {
            let magnitude = float.abs();
            let (body, suffix) = match (spec.kind, spec.precision) {
                (Some(FmtKind::Percent), precision) => (render_percent(magnitude, precision), "%"),
                (Some(FmtKind::Scientific), Some(precision)) => {
                    (format!("{magnitude:.*e}", precision as usize), "")
                }
                (Some(FmtKind::Scientific), None) => (format!("{magnitude:e}"), ""),
                (_, Some(precision)) => (format!("{magnitude:.*}", precision as usize), ""),
                (_, None) => (render_float(magnitude), ""),
            };
            // The sign bit, because `-0.0 < 0.0` is false and `{nz:.1}` must agree with `{nz}`.
            (body, suffix, float.is_sign_negative(), true)
        }
        FormatInput::Text(text) => (text, "", false, false),
    };

    if spec.comma && numeric {
        core = group_thousands(&core);
    }
    core.push_str(suffix);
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

/// Top-level text form: strings appear raw. Used by interpolation holes.
pub fn render_display(value: &Value, world: &RunWorld) -> String {
    match value {
        Value::Str(text) => text.to_string(),
        _ => render_debug(value, world),
    }
}

/// Nested text form: strings appear quoted. Used inside collections.
/// Iterative, because a value nests as deep as the program that built it.
pub fn render_debug(value: &Value, world: &RunWorld) -> String {
    let mut rendering = Rendering {
        world,
        text: String::new(),
        work: vec![Piece::Value(value)],
    };
    while let Some(piece) = rendering.work.pop() {
        match piece {
            Piece::Text(text) => rendering.text.push_str(text),
            Piece::Owned(text) => rendering.text.push_str(&text),
            Piece::Key(key) => rendering.render_key(key),
            Piece::Value(value) => rendering.render_value(value),
        }
    }
    rendering.text
}

/// A `Float`, which always shows a point or an exponent so it cannot read as an `Int`
/// ([spec/03](../../../../../docs/spec/03-types.md)). Rust's `Debug` for `f64` is that shape.
pub fn render_float(float: f64) -> String {
    debug_assert!(float.is_finite(), "non-finite Float reached Show");
    format!("{float:?}")
}

pub fn repeat_text(text: &str, times: usize) -> Result<String, &'static str> {
    let length = text
        .len()
        .checked_mul(times)
        .ok_or("repeat result is too large")?;
    if length == 0 {
        return Ok(String::new());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "repeat result is too large")?;
    bytes.extend_from_slice(text.as_bytes());
    while bytes.len() < length {
        let copied = bytes.len().min(length - bytes.len());
        bytes.extend_from_within(..copied);
    }
    Ok(String::from_utf8(bytes).expect("repeating UTF-8 preserves UTF-8"))
}

fn push_keys<'value>(
    work: &mut Vec<Piece<'value>>,
    open: &'static str,
    close: &'static str,
    key: KeyRef<'value>,
    items: &[usize],
) {
    push_delimited(
        work,
        Piece::Text(open),
        close,
        items.len(),
        |work, index| {
            work.push(Piece::Key(key.child(items[index])));
        },
    );
}

// Pushed backwards, because the stack pops the last piece first.
fn push_delimited<'value>(
    work: &mut Vec<Piece<'value>>,
    open: Piece<'value>,
    close: &'static str,
    count: usize,
    mut push_item: impl FnMut(&mut Vec<Piece<'value>>, usize),
) {
    work.push(Piece::Text(close));
    for index in (0..count).rev() {
        push_item(work, index);
        if index > 0 {
            work.push(Piece::Text(", "));
        }
    }
    work.push(open);
}

/// A scalar's text, which display and debug rendering share.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::Int(value) => value.to_string(),
        Value::Float(value) => render_float(*value),
        Value::Fixed(value) => value.to_string(),
        Value::Raw(value) => value.to_string(),
        Value::Bool(value) => value.to_string(),
        other => unreachable!("{other:?} is not a scalar"),
    }
}

fn push_values<'value>(
    work: &mut Vec<Piece<'value>>,
    open: &'static str,
    close: &'static str,
    values: &'value [Value],
) {
    push_delimited(
        work,
        Piece::Text(open),
        close,
        values.len(),
        |work, index| {
            work.push(Piece::Value(&values[index]));
        },
    );
}

fn render_percent(magnitude: f64, precision: Option<u32>) -> String {
    debug_assert!(magnitude.is_finite() && !magnitude.is_sign_negative());
    match precision {
        Some(precision) => render_percent_fixed(magnitude, precision),
        None => render_percent_shortest(magnitude),
    }
}

/// A number with `,` every three digits of its integer part.
fn group_thousands(core: &str) -> String {
    if core.contains(['e', 'E']) {
        return core.to_string();
    }
    let (int_part, rest) = match core.find('.') {
        Some(point) => core.split_at(point),
        None => (core, ""),
    };
    let digits: Vec<char> = int_part.chars().collect();
    let mut grouped = String::new();
    for (index, digit) in digits.iter().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(*digit);
    }
    grouped.push_str(rest);
    grouped
}

fn render_percent_fixed(magnitude: f64, precision: u32) -> String {
    let precision = precision as usize;
    // Rounding x at p + 2 places is rounding 100x at p places.
    // Every finite binary64 value is a multiple of 2^-1074.
    let digits = (precision + 2).min(1074);
    let source = format!("{magnitude:.digits$}");
    let (integer, fraction) = source
        .split_once('.')
        .expect("percent source has two fractional digits");
    let mut shifted = format!("{integer}{}", &fraction[..2]);
    let first_digit = shifted
        .bytes()
        .position(|digit| digit != b'0')
        .unwrap_or(shifted.len() - 1);
    shifted.drain(..first_digit);
    if precision > 0 {
        shifted.push('.');
        shifted.push_str(&fraction[2..]);
        shifted.extend(std::iter::repeat_n('0', precision + 2 - digits));
    }
    shifted
}

fn render_percent_shortest(magnitude: f64) -> String {
    if magnitude == 0.0 {
        return "0.0".to_string();
    }
    let scientific = format!("{magnitude:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("finite scientific Float has an exponent");
    let exponent = exponent
        .parse::<i32>()
        .expect("Float exponent is an integer")
        + 2;
    let digits = mantissa.replace('.', "");

    // The same fixed/scientific boundary `render_float` uses, after scaling.
    if !(-4..16).contains(&exponent) {
        let mut scaled = String::new();
        scaled.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            scaled.push('.');
            scaled.push_str(&digits[1..]);
        }
        scaled.push('e');
        scaled.push_str(&exponent.to_string());
        return scaled;
    }

    let point = exponent + 1;
    if point <= 0 {
        return format!("0.{}{digits}", "0".repeat((-point) as usize));
    }
    let point = point as usize;
    if point >= digits.len() {
        return format!("{}{}.0", digits, "0".repeat(point - digits.len()));
    }
    format!("{}.{}", &digits[..point], &digits[point..])
}
