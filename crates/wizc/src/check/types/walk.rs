use super::{Ty, TypeNames, anonymous_param};

pub(super) enum Rewrite<'a> {
    Descend(&'a Ty),
    Replace(Ty),
}

enum Build<'a> {
    Enter(&'a Ty),
    Finish(&'a Ty, usize),
}

fn leaf(ty: &Ty) -> Option<Ty> {
    Some(match ty {
        Ty::Int => Ty::Int,
        Ty::Float => Ty::Float,
        Ty::Bool => Ty::Bool,
        Ty::Str => Ty::Str,
        Ty::Never => Ty::Never,
        Ty::Error => Ty::Error,
        Ty::Param(index) => Ty::Param(*index),
        Ty::Var(index) => Ty::Var(*index),
        Ty::Tuple(_)
        | Ty::List(_)
        | Ty::Map(_, _)
        | Ty::Set(_)
        | Ty::Deque(_)
        | Ty::Heap(_)
        | Ty::Fn(_, _)
        | Ty::Task(_)
        | Ty::Chan(_)
        | Ty::Struct(_, _)
        | Ty::Enum(_, _) => return None,
    })
}

impl Ty {
    pub(super) fn children(&self) -> impl DoubleEndedIterator<Item = &Ty> {
        let (items, first, last): (&[Ty], Option<&Ty>, Option<&Ty>) = match self {
            Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => (items, None, None),
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => (&[], Some(inner), None),
            Ty::Map(key, value) => (&[], Some(key), Some(value)),
            Ty::Fn(params, ret) => (params, Some(ret), None),
            Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Str
            | Ty::Never
            | Ty::Error
            | Ty::Param(_)
            | Ty::Var(_) => (&[], None, None),
        };
        items.iter().chain(first).chain(last)
    }
}

pub(super) fn rebuild<'a>(ty: &'a Ty, mut rewrite: impl FnMut(&'a Ty) -> Rewrite<'a>) -> Ty {
    let ty = match rewrite(ty) {
        Rewrite::Replace(value) => return value,
        Rewrite::Descend(value) => value,
    };
    if let Some(value) = leaf(ty) {
        return value;
    }
    let mut pending = vec![Build::Finish(ty, 0)];
    pending.extend(ty.children().rev().map(Build::Enter));
    let mut completed = Vec::new();
    while let Some(step) = pending.pop() {
        match step {
            Build::Enter(original) => {
                let ty = match rewrite(original) {
                    Rewrite::Replace(value) => {
                        completed.push(value);
                        continue;
                    }
                    Rewrite::Descend(value) => value,
                };
                if let Some(value) = leaf(ty) {
                    completed.push(value);
                } else {
                    pending.push(Build::Finish(ty, completed.len()));
                    pending.extend(ty.children().rev().map(Build::Enter));
                }
            }
            Build::Finish(original, start) => {
                let value = match original {
                    Ty::Tuple(_) => Ty::Tuple(completed.split_off(start)),
                    Ty::List(_) => Ty::List(Box::new(completed.pop().expect("list element"))),
                    Ty::Set(_) => Ty::Set(Box::new(completed.pop().expect("set element"))),
                    Ty::Deque(_) => Ty::Deque(Box::new(completed.pop().expect("deque element"))),
                    Ty::Heap(_) => Ty::Heap(Box::new(completed.pop().expect("heap element"))),
                    Ty::Task(_) => Ty::Task(Box::new(completed.pop().expect("task result"))),
                    Ty::Chan(_) => Ty::Chan(Box::new(completed.pop().expect("channel element"))),
                    Ty::Map(_, _) => {
                        let value = completed.pop().expect("map value");
                        let key = completed.pop().expect("map key");
                        Ty::Map(Box::new(key), Box::new(value))
                    }
                    Ty::Fn(_, _) => {
                        let ret = completed.pop().expect("function result");
                        Ty::Fn(completed.split_off(start), Box::new(ret))
                    }
                    Ty::Struct(id, _) => Ty::Struct(*id, completed.split_off(start)),
                    Ty::Enum(id, _) => Ty::Enum(*id, completed.split_off(start)),
                    Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Never
                    | Ty::Error
                    | Ty::Param(_)
                    | Ty::Var(_) => unreachable!("leaf types finish on entry"),
                };
                completed.push(value);
            }
        }
    }
    assert_eq!(completed.len(), 1);
    completed.pop().expect("rebuilt type")
}

impl Clone for Ty {
    fn clone(&self) -> Self {
        rebuild(self, Rewrite::Descend)
    }
}

impl PartialEq for Ty {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((left, right)) = pending.pop() {
            match (left, right) {
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Param(left), Ty::Param(right)) | (Ty::Var(left), Ty::Var(right))
                    if left == right => {}
                (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
                    pending.extend(left.iter().zip(right).rev());
                }
                (Ty::Struct(left_id, left), Ty::Struct(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    pending.extend(left.iter().zip(right).rev());
                }
                (Ty::Enum(left_id, left), Ty::Enum(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    pending.extend(left.iter().zip(right).rev());
                }
                (Ty::Fn(left, left_ret), Ty::Fn(right, right_ret)) if left.len() == right.len() => {
                    pending.push((left_ret, right_ret));
                    pending.extend(left.iter().zip(right).rev());
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right))
                | (Ty::Task(left), Ty::Task(right))
                | (Ty::Chan(left), Ty::Chan(right)) => {
                    pending.push((left, right));
                }
                (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                    pending.push((left_value, right_value));
                    pending.push((left_key, right_key));
                }
                _ => return false,
            }
        }
        true
    }
}

pub(super) fn discard(types: impl IntoIterator<Item = Ty>) {
    let mut pending = Vec::new();
    for ty in types {
        pending.push(ty);
        while let Some(ty) = pending.pop() {
            match ty {
                Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => {
                    pending.extend(items)
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => pending.push(*inner),
                Ty::Map(key, value) => {
                    pending.push(*value);
                    pending.push(*key);
                }
                Ty::Fn(params, ret) => {
                    pending.push(*ret);
                    pending.extend(params);
                }
                Ty::Int
                | Ty::Float
                | Ty::Bool
                | Ty::Str
                | Ty::Never
                | Ty::Error
                | Ty::Param(_)
                | Ty::Var(_) => {}
            }
        }
    }
}

enum Print<'a> {
    Type(&'a Ty),
    Text(&'static str),
}

fn separated<'a>(pending: &mut Vec<Print<'a>>, types: &'a [Ty]) {
    for (index, ty) in types.iter().enumerate().rev() {
        pending.push(Print::Type(ty));
        if index > 0 {
            pending.push(Print::Text(", "));
        }
    }
}

pub(super) fn write(out: &mut String, ty: &Ty, names: &dyn TypeNames) {
    let mut pending = vec![Print::Type(ty)];
    while let Some(step) = pending.pop() {
        let ty = match step {
            Print::Text(text) => {
                out.push_str(text);
                continue;
            }
            Print::Type(ty) => ty,
        };
        match ty {
            Ty::Int => out.push_str("Int"),
            Ty::Float => out.push_str("Float"),
            Ty::Bool => out.push_str("Bool"),
            Ty::Str => out.push_str("String"),
            Ty::Never => out.push_str("Never"),
            Ty::Error => out.push_str("{error}"),
            Ty::Var(_) => out.push('_'),
            Ty::Param(index) => match names.param_name(*index) {
                Some(name) => out.push_str(name),
                None => out.push_str(&anonymous_param(*index)),
            },
            Ty::Tuple(items) => {
                out.push('(');
                pending.push(Print::Text(")"));
                separated(&mut pending, items);
            }
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => {
                out.push_str(match ty {
                    Ty::List(_) => "List<",
                    Ty::Set(_) => "Set<",
                    Ty::Deque(_) => "Deque<",
                    Ty::Heap(_) => "Heap<",
                    Ty::Task(_) => "Task<",
                    Ty::Chan(_) => "Channel<",
                    _ => unreachable!("unary type"),
                });
                pending.push(Print::Text(">"));
                pending.push(Print::Type(inner));
            }
            Ty::Map(key, value) => {
                out.push_str("Map<");
                pending.push(Print::Text(">"));
                pending.push(Print::Type(value));
                pending.push(Print::Text(", "));
                pending.push(Print::Type(key));
            }
            Ty::Fn(params, ret) => {
                out.push_str("fn(");
                if !ret.is_unit() {
                    pending.push(Print::Type(ret));
                    pending.push(Print::Text(" -> "));
                }
                pending.push(Print::Text(")"));
                separated(&mut pending, params);
            }
            Ty::Struct(id, args) => {
                out.push_str(names.struct_name(*id));
                if !args.is_empty() {
                    out.push('<');
                    pending.push(Print::Text(">"));
                    separated(&mut pending, args);
                }
            }
            Ty::Enum(id, args) => {
                out.push_str(names.enum_name(*id));
                if !args.is_empty() {
                    out.push('<');
                    pending.push(Print::Text(">"));
                    separated(&mut pending, args);
                }
            }
        }
    }
}
