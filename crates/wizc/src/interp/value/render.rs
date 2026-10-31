use crate::ast::{Align, FmtKind, FormatSpec};
use crate::check::types::{EnumId, StructId};
use crate::check::world::World;
use crate::interp::key::{KeyRef, KeyView};

use super::{MapKey, Value, compare_values};

/// Applies a `{expr:spec}` format spec: `[align][sign][0][width][,][.prec][type]`.
pub(crate) fn format_value(value: &Value, spec: &FormatSpec, world: &World) -> String {
    let (mut core, suffix, negative, numeric) = match value {
        Value::Int(_) | Value::Fixed(_) => {
            let exact = value.as_integer().expect("an integer").exact();
            let magnitude = exact.magnitude();
            let digits = match spec.kind {
                Some(FmtKind::HexLower) => format!("{magnitude:x}"),
                Some(FmtKind::HexUpper) => format!("{magnitude:X}"),
                Some(FmtKind::Binary) => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            (digits, "", exact.is_negative(), true)
        }
        Value::Float(f) => {
            let magnitude = f.abs();
            let (body, suffix) = match (spec.kind, spec.precision) {
                (Some(FmtKind::Percent), precision) => (render_percent(magnitude, precision), "%"),
                (Some(FmtKind::Scientific), Some(p)) => {
                    (format!("{magnitude:.*e}", p as usize), "")
                }
                (Some(FmtKind::Scientific), None) => (format!("{magnitude:e}"), ""),
                (_, Some(p)) => (format!("{magnitude:.*}", p as usize), ""),
                (_, None) => (render_float(magnitude), ""),
            };
            // `-0.0 < 0.0` is false, so the sign was dropped under a precision
            // spec and kept without one: `{nz:.1}` printed `0.0` where `{nz}`
            // printed `-0`. The sign bit is what says which it is.
            (body, suffix, f.is_sign_negative(), true)
        }
        other => (render_display(other, world), "", false, false),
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
    // `format!` did: the pieces are just named now instead of nested.
    enum Piece<'value> {
        Value(&'value Value),
        Key(KeyRef<'value>),
        Owned(String),
        Text(&'static str),
    }
    /// `count` items separated by `", "`, pushed so they come back out in the
    /// order they were written: a stack pops backwards.
    fn push_commas<'work>(
        work: &mut Vec<Piece<'work>>,
        count: usize,
        mut push: impl FnMut(&mut Vec<Piece<'work>>, usize),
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
            Piece::Key(key) => {
                match key.view() {
                    KeyView::Int(value) => out.push_str(&value.to_string()),
                    KeyView::Fixed(value) => out.push_str(&value.to_string()),
                    KeyView::Str(value) => out.push_str(&format!("{value:?}")),
                    KeyView::Bytes(value) => out.push_str(&value.to_string()),
                    KeyView::Bool(value) => out.push_str(&value.to_string()),
                    KeyView::Tuple(items) => {
                        work.push(Piece::Text(")"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("("));
                    }
                    KeyView::List(items) => {
                        work.push(Piece::Text("]"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("["));
                    }
                    KeyView::Deque(items) => {
                        work.push(Piece::Text("])"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("Deque(["));
                    }
                    KeyView::Struct(id, fields) => {
                        let info = world.struct_info(StructId(id));
                        work.push(Piece::Text(")"));
                        push_commas(
                            &mut work,
                            fields.len().min(info.fields.len()),
                            |work, index| {
                                work.push(Piece::Key(key.child(fields[index])));
                                work.push(Piece::Owned(format!("{}: ", info.fields[index].0)));
                            },
                        );
                        work.push(Piece::Owned(format!("{}(", info.name)));
                    }
                    KeyView::Enum(id, variant, payload) => {
                        let info = world.enum_info(EnumId(id));
                        let name = &info.variants[variant as usize].0;
                        let labels = info.variant_labels(variant);
                        if payload.is_empty() {
                            out.push_str(name);
                        } else {
                            work.push(Piece::Text(")"));
                            push_commas(&mut work, payload.len(), |work, index| {
                                work.push(Piece::Key(key.child(payload[index])));
                                if let Some(label) = labels.get(index) {
                                    work.push(Piece::Owned(format!("{label}: ")));
                                }
                            });
                            work.push(Piece::Owned(format!("{name}(")));
                        }
                    }
                    KeyView::Map(entries) => {
                        if entries.is_empty() {
                            out.push_str("[:]");
                        } else {
                            work.push(Piece::Text("]"));
                            push_commas(&mut work, entries.len(), |work, index| {
                                let (entry_key, value) = entries[index];
                                work.push(Piece::Key(key.child(value)));
                                work.push(Piece::Text(": "));
                                work.push(Piece::Key(key.child(entry_key)));
                            });
                            work.push(Piece::Text("["));
                        }
                    }
                    KeyView::Set(items) => {
                        work.push(Piece::Text("])"));
                        push_commas(&mut work, items.len(), |work, index| {
                            work.push(Piece::Key(key.child(items[index])))
                        });
                        work.push(Piece::Text("Set(["));
                    }
                }
                continue;
            }
            Piece::Value(value) => value,
        };
        match value {
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Float(f) => out.push_str(&render_float(*f)),
            Value::Fixed(n) => out.push_str(&n.to_string()),
            Value::Raw(f) => out.push_str(&f.to_string()),
            Value::Bool(b) => out.push_str(&b.to_string()),
            Value::Unit => out.push_str("()"),
            Value::Str(s) => out.push_str(&format!("{:?}", s.as_ref())),
            Value::Bytes(bytes) => out.push_str(&bytes.to_string()),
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
                    work.push(Piece::Key(key.root_ref()));
                });
                work.push(Piece::Text("["));
            }
            Value::Set(set) => {
                work.push(Piece::Text("])"));
                let elements: Vec<&MapKey> = set.iter().collect();
                push_commas(&mut work, elements.len(), |work, index| {
                    work.push(Piece::Key(elements[index].root_ref()))
                });
                work.push(Piece::Text("Set(["));
            }
            // A heap's only observable order is the order things leave it in,
            // so that is the order it renders in ([ADR-0094]).
            Value::Heap(values) => {
                let mut ordered: Vec<&Value> = values.iter().collect();
                ordered.sort_by(|left, right| compare_values(world.desc, left, right));
                work.push(Piece::Text("])"));
                push_commas(&mut work, ordered.len(), |work, index| {
                    work.push(Piece::Value(ordered[index]))
                });
                work.push(Piece::Text("Heap(["));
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
                let info = world.enum_info(*id);
                let name = &info.variants[*variant as usize].0;
                let labels = info.variant_labels(*variant);
                if payload.is_empty() {
                    out.push_str(name);
                } else {
                    work.push(Piece::Text(")"));
                    push_commas(&mut work, payload.len(), |work, index| {
                        work.push(Piece::Value(&payload[index]));
                        if let Some(label) = labels.get(index) {
                            work.push(Piece::Owned(format!("{label}: ")));
                        }
                    });
                    work.push(Piece::Owned(format!("{name}(")));
                }
            }
            Value::Fn(value) => out.push_str(&format!(
                "fn {}",
                world.fn_info(world.fn_id(value.module, value.site)).name
            )),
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
/// `Int` and `Float` never mix implicitly ([spec/03](../../../../../docs/spec/03-types.md)),
/// so a language that prints `2.0` as `2` prints two different types the same
/// way, and the reader of the output has no way to tell which they are looking
/// at. A finite `Float` always carries a point or an exponent.
///
/// Rust's `Debug` for `f64` is that shape and its `Display` is not: it keeps
/// the point on an integral value, and switches to an exponent rather than
/// writing the three hundred digits `1e300` used to print.
pub(super) fn render_float(f: f64) -> String {
    debug_assert!(f.is_finite(), "non-finite Float reached Show");
    format!("{f:?}")
}

pub(crate) fn repeat_text(text: &str, times: usize) -> Result<String, &'static str> {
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

fn render_percent(magnitude: f64, precision: Option<u32>) -> String {
    debug_assert!(magnitude.is_finite() && !magnitude.is_sign_negative());
    match precision {
        Some(precision) => render_percent_fixed(magnitude, precision),
        None => render_percent_shortest(magnitude),
    }
}

/// Inserts `,` every three digits of the integer part.
fn group_thousands(core: &str) -> String {
    if core.contains(['e', 'E']) {
        return core.to_string();
    }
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

fn render_percent_fixed(magnitude: f64, precision: u32) -> String {
    let precision = precision as usize;
    // Rounding x at p + 2 places is rounding 100x at p places.
    let source = format!("{magnitude:.*}", precision + 2);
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
        let mut out = String::new();
        out.push(digits.as_bytes()[0] as char);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push_str(&exponent.to_string());
        return out;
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
