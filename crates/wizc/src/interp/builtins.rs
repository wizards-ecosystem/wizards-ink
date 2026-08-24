//! The prelude and `std` primitives, shared by every backend.
//!
//! A builtin talks to its host through [`Host`] rather than to one evaluator,
//! so the tree-walker and the bytecode VM run byte-for-byte the same `print`,
//! the same `parse_int`, and the same `map`.

use std::io::Write;
use std::rc::Rc;

use crate::check::types::ModuleId;
use crate::check::world::{Builtin, World};
use crate::interp::Panic;
use crate::interp::eval::canonical;
use crate::interp::value::{MapKey, Value, render_debug};
use crate::span::Span;

/// What a builtin needs from whichever machine is running it.
pub trait Host {
    fn world(&self) -> &World;
    fn out(&mut self) -> &mut dyn Write;
    fn cli_args(&self) -> &[String];
    fn next_random(&mut self) -> u64;
    /// Calls back into Wizzy — `map` and `filter` need it.
    fn call_value(
        &mut self,
        f: Value,
        args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Result<Value, Box<Panic>>;
    fn raise(&self, module: ModuleId, span: Span, message: String) -> Box<Panic>;
}

pub type Outcome = Result<(Value, Option<Value>), Box<Panic>>;

impl dyn Host + '_ {
    fn panic_at(&self, module: ModuleId, span: Span, message: impl Into<String>) -> Box<Panic> {
        self.raise(module, span, message.into())
    }

    /// Runs one builtin. Returns the result plus, for inout builtins, the new
    /// value of the first argument (written back to the caller's place).
    pub fn builtin(
        &mut self,
        kind: Builtin,
        mut args: Vec<Value>,
        module: ModuleId,
        span: Span,
    ) -> Outcome {
        use Builtin as B;

        let plain = |value: Value| Ok((value, None));
        match kind {
            B::Print => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                writeln!(self.out(), "{s}")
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
                plain(Value::Float(canonical(f.sqrt())))
            }
            B::AbsInt => {
                let Value::Int(n) = args[0] else {
                    unreachable!()
                };
                match n.checked_abs() {
                    Some(v) => plain(Value::Int(v)),
                    None => Err(self.panic_at(module, span, "Int overflow in `abs`")),
                }
            }
            B::AbsFloat => {
                let Value::Float(f) = args[0] else {
                    unreachable!()
                };
                plain(Value::Float(f.abs()))
            }
            B::MinInt | B::MaxInt => {
                let (Value::Int(a), Value::Int(b)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let v = if kind == B::MinInt {
                    *a.min(b)
                } else {
                    *a.max(b)
                };
                plain(Value::Int(v))
            }
            B::MinFloat | B::MaxFloat => {
                let (Value::Float(a), Value::Float(b)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                let v = if kind == B::MinFloat {
                    a.min(*b)
                } else {
                    a.max(*b)
                };
                plain(Value::Float(canonical(v)))
            }
            B::FloatOf => {
                let Value::Int(n) = args[0] else {
                    unreachable!()
                };
                plain(Value::Float(n as f64))
            }
            B::IntOf => {
                let Value::Float(f) = args[0] else {
                    unreachable!()
                };
                let t = f.trunc();
                if !t.is_finite() || t < i64::MIN as f64 || t >= i64::MAX as f64 {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("Float value {f} does not fit in Int"),
                    ));
                }
                plain(Value::Int(t as i64))
            }

            B::ListPush => {
                let x = args.pop().expect("arg");
                let Value::List(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                Rc::make_mut(&mut items).push(x);
                Ok((Value::unit(), Some(Value::List(items))))
            }
            B::ListPop => {
                let Value::List(mut items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let popped = Rc::make_mut(&mut items).pop();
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
            B::ListMap => {
                let f = args.pop().expect("arg");
                let Value::List(items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let mut out = Vec::with_capacity(items.len());
                for item in items.iter() {
                    out.push(self.call_value(f.clone(), vec![item.clone()], module, span)?);
                }
                plain(Value::List(Rc::new(out)))
            }
            B::ListFilter => {
                let f = args.pop().expect("arg");
                let Value::List(items) = args.pop().expect("arg") else {
                    unreachable!()
                };
                let mut out = Vec::new();
                for item in items.iter() {
                    let keep = self.call_value(f.clone(), vec![item.clone()], module, span)?;
                    if matches!(keep, Value::Bool(true)) {
                        out.push(item.clone());
                    }
                }
                plain(Value::List(Rc::new(out)))
            }
            B::ListSort => {
                let Value::List(items) = &args[0] else {
                    unreachable!()
                };
                let mut sorted = items.as_ref().clone();
                sorted.sort_by(crate::interp::value::compare_values);
                Ok((Value::unit(), Some(Value::List(Rc::new(sorted)))))
            }
            B::ListSwap => {
                let Value::Int(j) = args[2] else {
                    unreachable!()
                };
                let Value::Int(i) = args[1] else {
                    unreachable!()
                };
                let Value::List(mut items) = args.swap_remove(0) else {
                    unreachable!()
                };
                let len = items.len();
                let valid = |n: i64| usize::try_from(n).ok().filter(|&n| n < len);
                match (valid(i), valid(j)) {
                    (Some(a), Some(b)) => {
                        Rc::make_mut(&mut items).swap(a, b);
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
                let removed = Rc::make_mut(&mut map).remove(&key);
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
                plain(Value::List(Rc::new(
                    map.iter().map(|(k, _)| k.to_value()).collect(),
                )))
            }
            B::MapValues => {
                let Value::Map(map) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(Rc::new(
                    map.iter().map(|(_, v)| v.clone()).collect(),
                )))
            }

            B::StrLen => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Int(s.len() as i64))
            }
            B::StrChars => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(Rc::new(
                    s.chars().map(|c| Value::str(c.to_string())).collect(),
                )))
            }
            B::StrLines => {
                let Value::Str(s) = &args[0] else {
                    unreachable!()
                };
                plain(Value::List(Rc::new(s.lines().map(Value::str).collect())))
            }
            B::StrSplit => {
                let (Value::Str(s), Value::Str(sep)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                if sep.is_empty() {
                    return Err(self.panic_at(module, span, "split separator must not be empty"));
                }
                plain(Value::List(Rc::new(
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
                plain(match s.parse::<f64>() {
                    Ok(f) => self.ok_value(Value::Float(canonical(f))),
                    Err(_) => self.err_value(self.parse_error(s)),
                })
            }

            B::OptUnwrap => {
                let Value::Enum {
                    variant, payload, ..
                } = &args[0]
                else {
                    unreachable!()
                };
                if *variant == 0 {
                    plain(payload[0].clone())
                } else {
                    Err(self.panic_at(module, span, "unwrap on None"))
                }
            }
            B::OptUnwrapOr => {
                let Value::Enum {
                    variant, payload, ..
                } = &args[0]
                else {
                    unreachable!()
                };
                plain(if *variant == 0 {
                    payload[0].clone()
                } else {
                    args[1].clone()
                })
            }
            B::OptMap => {
                let f = args.pop().expect("arg");
                let Value::Enum {
                    variant, payload, ..
                } = &args[0]
                else {
                    unreachable!()
                };
                if *variant == 0 {
                    let mapped = self.call_value(f, vec![payload[0].clone()], module, span)?;
                    plain(self.some_value(mapped))
                } else {
                    plain(self.builtin_none())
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
                    plain(payload[0].clone())
                } else {
                    let shown = render_debug(&payload[0], self.world());
                    Err(self.panic_at(module, span, format!("unwrap on Err({shown})")))
                }
            }
            B::ResUnwrapOr => {
                let Value::Enum {
                    variant, payload, ..
                } = &args[0]
                else {
                    unreachable!()
                };
                plain(if *variant == 0 {
                    payload[0].clone()
                } else {
                    args[1].clone()
                })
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
                plain(match std::fs::read_to_string(path.as_ref()) {
                    Ok(text) => self.ok_value(Value::str(text)),
                    Err(e) => self.err_value(self.fs_error(&e, path)),
                })
            }
            B::FsWriteText => {
                let (Value::Str(path), Value::Str(text)) = (&args[0], &args[1]) else {
                    unreachable!()
                };
                plain(match std::fs::write(path.as_ref(), text.as_ref()) {
                    Ok(()) => self.ok_value(Value::unit()),
                    Err(e) => self.err_value(self.fs_error(&e, path)),
                })
            }
            B::FsExists => {
                let Value::Str(path) = &args[0] else {
                    unreachable!()
                };
                plain(Value::Bool(std::path::Path::new(path.as_ref()).exists()))
            }
            B::EnvArgs => plain(Value::List(Rc::new(
                self.cli_args().iter().map(Value::str).collect(),
            ))),
            B::EnvVar => {
                let Value::Str(name) = &args[0] else {
                    unreachable!()
                };
                match std::env::var(name.as_ref()) {
                    Ok(value) => plain(self.some_value(Value::str(value))),
                    Err(_) => plain(self.builtin_none()),
                }
            }
            B::TimeNowMs => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                plain(Value::Int(now))
            }
            B::TimeSleepMs => {
                let Value::Int(ms) = args[0] else {
                    unreachable!()
                };
                if ms < 0 {
                    return Err(self.panic_at(module, span, "sleep_ms needs a duration >= 0"));
                }
                std::thread::sleep(std::time::Duration::from_millis(ms as u64));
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
                let draw = (self.next_random() as u128) % span_len;
                plain(Value::Int((*low as i128 + draw as i128) as i64))
            }
            // Scheduling lives in the machine, not in a host call: only the VM
            // can park the caller. The tree-walker is the frozen v0.1 backend.
            B::TaskJoin | B::ChanNew | B::ChanSend | B::ChanReceive | B::ChanClose => {
                Err(self.panic_at(module, span, crate::interp::VM_ONLY))
            }
            B::RandomFloat => {
                // 53 bits of mantissa, the widest draw that stays exact in f64.
                let bits = self.next_random() >> 11;
                plain(Value::Float(bits as f64 / (1u64 << 53) as f64))
            }
            B::IoReadLine => {
                let mut line = String::new();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) => plain(self.builtin_none()),
                    Ok(_) => {
                        if line.ends_with('\n') {
                            line.pop();
                            if line.ends_with('\r') {
                                line.pop();
                            }
                        }
                        plain(self.some_value(Value::str(line)))
                    }
                    Err(e) => Err(self.panic_at(module, span, format!("stdin failed: {e}"))),
                }
            }
        }
    }

    pub fn some_value(&self, inner: Value) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 0,
            payload: Rc::new(vec![inner]),
        }
    }

    pub fn builtin_none(&self) -> Value {
        Value::Enum {
            id: self.world().option,
            variant: 1,
            payload: Rc::new(Vec::new()),
        }
    }

    fn ok_value(&self, value: Value) -> Value {
        Value::Enum {
            id: self.world().result,
            variant: 0,
            payload: Rc::new(vec![value]),
        }
    }

    fn err_value(&self, error: Value) -> Value {
        Value::Enum {
            id: self.world().result,
            variant: 1,
            payload: Rc::new(vec![error]),
        }
    }

    fn parse_error(&self, text: &str) -> Value {
        Value::Enum {
            id: self.world().parse_error,
            variant: 0,
            payload: Rc::new(vec![Value::str(text)]),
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
            payload: Rc::new(vec![Value::str(detail)]),
        }
    }
}
