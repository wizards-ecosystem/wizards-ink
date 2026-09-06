use super::materialize::{Controlled, Materializer, Ordinary, ordinary};
use super::{Ty, TypeNames};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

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
    pub(in crate::check) fn children(&self) -> impl DoubleEndedIterator<Item = &Ty> {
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

pub(super) fn copy<M: Materializer>(ty: &Ty, materializer: &M) -> Result<Ty, M::Error> {
    rebuild_with(ty, materializer, |ty| Ok(Rewrite::Descend(ty)))
}

pub(super) fn retirement_work(ty: &Ty, budget: &dyn Budget) -> Result<u64, CompilerError> {
    let work = retirement_work_for(ty, &Controlled(budget))?;
    u64::try_from(work).map_err(|_| budget.overflow_error())
}

pub(super) fn retirement_work_for<M: Materializer>(
    ty: &Ty,
    materializer: &M,
) -> Result<usize, M::Error> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    materializer.frame(&mut pending, &mut capacity, || ty)?;
    let mut work = 0;
    while !pending.is_empty() {
        materializer.work(1)?;
        let ty = pending.pop().expect("a pending type retirement");
        let containers = match ty {
            Ty::Tuple(_)
            | Ty::Struct(_, _)
            | Ty::Enum(_, _)
            | Ty::List(_)
            | Ty::Set(_)
            | Ty::Deque(_)
            | Ty::Heap(_)
            | Ty::Task(_)
            | Ty::Chan(_) => 1,
            Ty::Map(_, _) | Ty::Fn(_, _) => 2,
            _ => 0,
        };
        // Retirement visits each owned type and releases each Box/Vec container.
        work = materializer.add(work, 1 + containers)?;
        for child in ty.children().rev() {
            materializer.work(1)?;
            materializer.frame(&mut pending, &mut capacity, || child)?;
        }
    }
    materializer.poll()?;
    Ok(work)
}

pub(super) fn instantiate<M: Materializer>(
    ty: &Ty,
    args: &[Ty],
    materializer: &M,
) -> Result<Ty, M::Error> {
    rebuild_with(ty, materializer, |ty| match ty {
        Ty::Param(index) => {
            materializer.work(1)?;
            let value = match args.get(*index as usize) {
                Some(argument) => copy(argument, materializer)?,
                None => {
                    materializer.nodes(1)?;
                    Ty::Error
                }
            };
            Ok(Rewrite::Replace(value))
        }
        _ => Ok(Rewrite::Descend(ty)),
    })
}

pub(super) fn rebuild_with<'a, M: Materializer>(
    ty: &'a Ty,
    materializer: &M,
    mut rewrite: impl FnMut(&'a Ty) -> Result<Rewrite<'a>, M::Error>,
) -> Result<Ty, M::Error> {
    materializer.work(1)?;
    let ty = match rewrite(ty)? {
        Rewrite::Replace(value) => return Ok(value),
        Rewrite::Descend(value) => value,
    };
    materializer.nodes(1)?;
    if let Some(value) = leaf(ty) {
        return Ok(value);
    }
    let mut pending = Vec::new();
    let mut pending_capacity = 0;
    schedule_build(materializer, &mut pending, &mut pending_capacity, ty, 0)?;
    let mut completed = Vec::new();
    let mut completed_capacity = 0;
    while !pending.is_empty() {
        materializer.work(1)?;
        let step = pending.pop().expect("a pending type step");
        match step {
            Build::Enter(original) => {
                materializer.work(1)?;
                let ty = match rewrite(original)? {
                    Rewrite::Replace(value) => {
                        materializer.push(&mut completed, &mut completed_capacity, value)?;
                        continue;
                    }
                    Rewrite::Descend(value) => value,
                };
                materializer.nodes(1)?;
                if let Some(value) = leaf(ty) {
                    materializer.push(&mut completed, &mut completed_capacity, value)?;
                } else {
                    schedule_build(
                        materializer,
                        &mut pending,
                        &mut pending_capacity,
                        ty,
                        completed.len(),
                    )?;
                }
            }
            Build::Finish(original, start) => {
                materializer.work(1)?;
                let value = match original {
                    Ty::Tuple(_) => Ty::Tuple(materializer.split(&mut completed, start)?),
                    Ty::List(_) => {
                        Ty::List(materializer.boxed(completed.pop().expect("list element"))?)
                    }
                    Ty::Set(_) => {
                        Ty::Set(materializer.boxed(completed.pop().expect("set element"))?)
                    }
                    Ty::Deque(_) => {
                        Ty::Deque(materializer.boxed(completed.pop().expect("deque element"))?)
                    }
                    Ty::Heap(_) => {
                        Ty::Heap(materializer.boxed(completed.pop().expect("heap element"))?)
                    }
                    Ty::Task(_) => {
                        Ty::Task(materializer.boxed(completed.pop().expect("task result"))?)
                    }
                    Ty::Chan(_) => {
                        Ty::Chan(materializer.boxed(completed.pop().expect("channel element"))?)
                    }
                    Ty::Map(_, _) => {
                        let value = completed.pop().expect("map value");
                        let key = completed.pop().expect("map key");
                        Ty::Map(materializer.boxed(key)?, materializer.boxed(value)?)
                    }
                    Ty::Fn(_, _) => {
                        let ret = completed.pop().expect("function result");
                        Ty::Fn(
                            materializer.split(&mut completed, start)?,
                            materializer.boxed(ret)?,
                        )
                    }
                    Ty::Struct(id, _) => {
                        Ty::Struct(*id, materializer.split(&mut completed, start)?)
                    }
                    Ty::Enum(id, _) => Ty::Enum(*id, materializer.split(&mut completed, start)?),
                    Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Never
                    | Ty::Error
                    | Ty::Param(_)
                    | Ty::Var(_) => unreachable!("leaf types finish on entry"),
                };
                materializer.push(&mut completed, &mut completed_capacity, value)?;
            }
        }
    }
    assert_eq!(completed.len(), 1);
    materializer.poll()?;
    Ok(completed.pop().expect("rebuilt type"))
}

fn schedule_build<'a, M: Materializer>(
    materializer: &M,
    pending: &mut Vec<Build<'a>>,
    capacity: &mut u64,
    ty: &'a Ty,
    start: usize,
) -> Result<(), M::Error> {
    materializer.frame(pending, capacity, || Build::Finish(ty, start))?;
    for child in ty.children().rev() {
        materializer.work(1)?;
        materializer.frame(pending, capacity, || Build::Enter(child))?;
    }
    Ok(())
}

impl Clone for Ty {
    fn clone(&self) -> Self {
        ordinary(copy(self, &Ordinary))
    }
}

impl PartialEq for Ty {
    fn eq(&self, other: &Self) -> bool {
        ordinary(equal(self, other, &Ordinary))
    }
}

pub(super) fn equal<M: Materializer>(
    left: &Ty,
    right: &Ty,
    materializer: &M,
) -> Result<bool, M::Error> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    materializer.frame(&mut pending, &mut capacity, || (left, right))?;
    while !pending.is_empty() {
        materializer.work(3)?;
        let (left, right) = pending.pop().expect("a pending type pair");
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
                schedule_pairs(materializer, &mut pending, &mut capacity, left, right)?;
            }
            (Ty::Struct(left_id, left), Ty::Struct(right_id, right))
                if left_id == right_id && left.len() == right.len() =>
            {
                schedule_pairs(materializer, &mut pending, &mut capacity, left, right)?;
            }
            (Ty::Enum(left_id, left), Ty::Enum(right_id, right))
                if left_id == right_id && left.len() == right.len() =>
            {
                schedule_pairs(materializer, &mut pending, &mut capacity, left, right)?;
            }
            (Ty::Fn(left, left_ret), Ty::Fn(right, right_ret)) if left.len() == right.len() => {
                materializer.frame(&mut pending, &mut capacity, || {
                    (left_ret.as_ref(), right_ret.as_ref())
                })?;
                schedule_pairs(materializer, &mut pending, &mut capacity, left, right)?;
            }
            (Ty::List(left), Ty::List(right))
            | (Ty::Set(left), Ty::Set(right))
            | (Ty::Deque(left), Ty::Deque(right))
            | (Ty::Heap(left), Ty::Heap(right))
            | (Ty::Task(left), Ty::Task(right))
            | (Ty::Chan(left), Ty::Chan(right)) => {
                materializer.frame(&mut pending, &mut capacity, || {
                    (left.as_ref(), right.as_ref())
                })?;
            }
            (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                materializer.frame(&mut pending, &mut capacity, || {
                    (left_value.as_ref(), right_value.as_ref())
                })?;
                materializer.frame(&mut pending, &mut capacity, || {
                    (left_key.as_ref(), right_key.as_ref())
                })?;
            }
            _ => return Ok(false),
        }
    }
    materializer.poll()?;
    Ok(true)
}

fn schedule_pairs<'a, M: Materializer>(
    materializer: &M,
    pending: &mut Vec<(&'a Ty, &'a Ty)>,
    capacity: &mut u64,
    left: &'a [Ty],
    right: &'a [Ty],
) -> Result<(), M::Error> {
    for pair in left.iter().zip(right).rev() {
        materializer.work(2)?;
        materializer.frame(pending, capacity, || pair)?;
    }
    Ok(())
}

enum Print<'a> {
    Type(&'a Ty),
    Text(&'static str),
}

fn separated<'a, M: Materializer>(
    materializer: &M,
    pending: &mut Vec<Print<'a>>,
    capacity: &mut u64,
    types: &'a [Ty],
) -> Result<(), M::Error> {
    for (index, ty) in types.iter().enumerate().rev() {
        materializer.work(1)?;
        materializer.frame(pending, capacity, || Print::Type(ty))?;
        if index > 0 {
            materializer.frame(pending, capacity, || Print::Text(", "))?;
        }
    }
    Ok(())
}

pub(super) fn write<M: Materializer>(
    ty: &Ty,
    names: &dyn TypeNames,
    materializer: &M,
) -> Result<String, M::Error> {
    let mut out = String::new();
    let mut text_capacity = 0;
    let mut pending = Vec::new();
    let mut capacity = 0;
    materializer.frame(&mut pending, &mut capacity, || Print::Type(ty))?;
    while !pending.is_empty() {
        materializer.work(1)?;
        let step = pending.pop().expect("a pending display step");
        let ty = match step {
            Print::Text(text) => {
                materializer.append(&mut out, &mut text_capacity, text)?;
                continue;
            }
            Print::Type(ty) => ty,
        };
        materializer.work(1)?;
        match ty {
            Ty::Int => materializer.append(&mut out, &mut text_capacity, "Int")?,
            Ty::Float => materializer.append(&mut out, &mut text_capacity, "Float")?,
            Ty::Bool => materializer.append(&mut out, &mut text_capacity, "Bool")?,
            Ty::Str => materializer.append(&mut out, &mut text_capacity, "String")?,
            Ty::Never => materializer.append(&mut out, &mut text_capacity, "Never")?,
            Ty::Error => materializer.append(&mut out, &mut text_capacity, "{error}")?,
            Ty::Var(_) => materializer.append(&mut out, &mut text_capacity, "_")?,
            Ty::Param(index) => {
                materializer.work(1)?;
                match names.param_name(*index) {
                    Some(name) => materializer.append(&mut out, &mut text_capacity, name)?,
                    None => {
                        let name = anonymous_param(*index, materializer)?;
                        materializer.append(&mut out, &mut text_capacity, &name)?;
                    }
                }
            }
            Ty::Tuple(items) => {
                materializer.append(&mut out, &mut text_capacity, "(")?;
                materializer.frame(&mut pending, &mut capacity, || Print::Text(")"))?;
                separated(materializer, &mut pending, &mut capacity, items)?;
            }
            Ty::List(inner)
            | Ty::Set(inner)
            | Ty::Deque(inner)
            | Ty::Heap(inner)
            | Ty::Task(inner)
            | Ty::Chan(inner) => {
                materializer.append(
                    &mut out,
                    &mut text_capacity,
                    match ty {
                        Ty::List(_) => "List<",
                        Ty::Set(_) => "Set<",
                        Ty::Deque(_) => "Deque<",
                        Ty::Heap(_) => "Heap<",
                        Ty::Task(_) => "Task<",
                        Ty::Chan(_) => "Channel<",
                        _ => unreachable!("unary type"),
                    },
                )?;
                materializer.frame(&mut pending, &mut capacity, || Print::Text(">"))?;
                materializer.frame(&mut pending, &mut capacity, || Print::Type(inner))?;
            }
            Ty::Map(key, value) => {
                materializer.append(&mut out, &mut text_capacity, "Map<")?;
                materializer.frame(&mut pending, &mut capacity, || Print::Text(">"))?;
                materializer.frame(&mut pending, &mut capacity, || Print::Type(value))?;
                materializer.frame(&mut pending, &mut capacity, || Print::Text(", "))?;
                materializer.frame(&mut pending, &mut capacity, || Print::Type(key))?;
            }
            Ty::Fn(params, ret) => {
                materializer.append(&mut out, &mut text_capacity, "fn(")?;
                materializer.work(1)?;
                if !ret.is_unit() {
                    materializer.frame(&mut pending, &mut capacity, || Print::Type(ret))?;
                    materializer.frame(&mut pending, &mut capacity, || Print::Text(" -> "))?;
                }
                materializer.frame(&mut pending, &mut capacity, || Print::Text(")"))?;
                separated(materializer, &mut pending, &mut capacity, params)?;
            }
            Ty::Struct(id, args) => {
                materializer.work(1)?;
                materializer.append(&mut out, &mut text_capacity, names.struct_name(*id))?;
                if !args.is_empty() {
                    materializer.append(&mut out, &mut text_capacity, "<")?;
                    materializer.frame(&mut pending, &mut capacity, || Print::Text(">"))?;
                    separated(materializer, &mut pending, &mut capacity, args)?;
                }
            }
            Ty::Enum(id, args) => {
                materializer.work(1)?;
                materializer.append(&mut out, &mut text_capacity, names.enum_name(*id))?;
                if !args.is_empty() {
                    materializer.append(&mut out, &mut text_capacity, "<")?;
                    materializer.frame(&mut pending, &mut capacity, || Print::Text(">"))?;
                    separated(materializer, &mut pending, &mut capacity, args)?;
                }
            }
        }
    }
    materializer.poll()?;
    Ok(out)
}

fn anonymous_param<M: Materializer>(index: u32, materializer: &M) -> Result<String, M::Error> {
    const LETTERS: [&str; 7] = ["T", "U", "V", "W", "X", "Y", "Z"];
    materializer.work(1)?;
    match LETTERS.get(index as usize) {
        Some(letter) => {
            let mut output = String::new();
            materializer.append(&mut output, &mut 0, letter)?;
            Ok(output)
        }
        None => {
            materializer.work(1)?;
            materializer.format(format_args!("T{index}"))
        }
    }
}
