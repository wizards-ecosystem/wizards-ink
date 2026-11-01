use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::materialize::{Controlled, Ordinary, PrepaidText, PrepaidWorkspace, Producer, ordinary};
use super::{EffectRow, Row, Ty, TypeNames};

pub(super) enum Rewrite<'ty> {
    Descend(&'ty Ty),
    Replace(PrepaidTy),
}

impl Rewrite<'_> {
    pub(super) fn materialized_error<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        PrepaidTy::new(meter, || Ty::Error).map(Self::Replace)
    }

    pub(super) fn prepaid(value: PrepaidTy) -> Self {
        Self::Replace(value)
    }
}

pub(super) enum Build<'ty> {
    Enter(&'ty Ty),
    Finish(&'ty Ty, usize),
}

#[must_use]
pub(in crate::check) struct PrepaidTy(Ty);

impl PrepaidTy {
    pub(in crate::check) fn as_ref(&self) -> &Ty {
        &self.0
    }

    pub(super) fn new<M: Producer>(meter: &M, make: impl FnOnce() -> Ty) -> Result<Self, M::Error> {
        Ok(Self::reserve(meter)?.write(make()))
    }

    pub(in crate::check) fn transfer(self) -> Ty {
        self.0
    }

    fn reserve<M: Producer>(meter: &M) -> Result<TyPermit, M::Error> {
        meter.prepay_retirement(1)?;
        Ok(TyPermit)
    }

    fn finish(self) -> Ty {
        self.0
    }
}

struct TyPermit;

impl TyPermit {
    fn write(self, value: Ty) -> PrepaidTy {
        PrepaidTy(value)
    }
}

pub(super) enum Print<'ty> {
    Type(&'ty Ty),
    Text(&'static str),
    /// A function type's written row, rendered as its `uses` clause.
    Row(String),
}

impl Ty {
    pub(crate) fn children(&self) -> impl DoubleEndedIterator<Item = &Self> {
        let (items, first, last): (&[Self], Option<&Self>, Option<&Self>) = match self {
            Self::Tuple(items) | Self::Struct(_, items) | Self::Enum(_, items) => {
                (items, None, None)
            }
            Self::List(inner)
            | Self::Set(inner)
            | Self::Deque(inner)
            | Self::Heap(inner)
            | Self::Task(inner)
            | Self::Chan(inner) => (&[], Some(inner), None),
            Self::Map(key, value) => (&[], Some(key), Some(value)),
            Self::Fn(params, result, _) => (params, Some(result), None),
            Self::Int
            | Self::Float
            | Self::Fixed(_)
            | Self::Raw(_)
            | Self::Bool
            | Self::Str
            | Self::Bytes
            | Self::Never
            | Self::Error
            | Self::Param(_)
            | Self::Var(_) => (&[], None, None),
        };
        items.iter().chain(first).chain(last)
    }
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

pub(super) fn copy<M: Producer>(ty: &Ty, meter: &M) -> Result<Ty, M::Error> {
    rebuild_with(ty, meter, |ty| Ok(Rewrite::Descend(ty)))
}

pub(super) fn copy_prepaid<M: Producer>(ty: &Ty, meter: &M) -> Result<PrepaidTy, M::Error> {
    rebuild_prepaid(ty, meter, |ty| Ok(Rewrite::Descend(ty)))
}

pub(super) fn instantiate<M: Producer>(ty: &Ty, args: &[Ty], meter: &M) -> Result<Ty, M::Error> {
    rebuild_with(ty, meter, |ty| match ty {
        Ty::Param(index) => {
            meter.work(1)?;
            let value = match args.get(*index as usize) {
                Some(argument) => rebuild_prepaid(argument, meter, |ty| Ok(Rewrite::Descend(ty)))?,
                None => {
                    meter.nodes(1)?;
                    PrepaidTy::new(meter, || Ty::Error)?
                }
            };
            Ok(Rewrite::prepaid(value))
        }
        _ => Ok(Rewrite::Descend(ty)),
    })
}

pub(super) fn rebuild_with<'ty, M: Producer>(
    ty: &'ty Ty,
    meter: &M,
    rewrite: impl FnMut(&'ty Ty) -> Result<Rewrite<'ty>, M::Error>,
) -> Result<Ty, M::Error> {
    let value = rebuild_prepaid(ty, meter, rewrite)?;
    meter.poll()?;
    Ok(value.finish())
}

pub(super) fn rebuild_prepaid<'ty, M: Producer>(
    ty: &'ty Ty,
    meter: &M,
    rewrite: impl FnMut(&'ty Ty) -> Result<Rewrite<'ty>, M::Error>,
) -> Result<PrepaidTy, M::Error> {
    rebuild_nominals(ty, meter, rewrite, Ok, Ok, copy_row, Ok)
}

/// The same row, which a rebuilt function type carries over.
pub(super) fn copy_row<E>(row: &Row) -> Result<Row, E> {
    Ok(row.clone())
}

pub(super) fn copy_rebinding(
    ty: &Ty,
    budget: &dyn Budget,
    structs: impl FnMut(super::StructId) -> Result<super::StructId, CompilerError>,
    enums: impl FnMut(super::EnumId) -> Result<super::EnumId, CompilerError>,
    effects: impl FnMut(&Row) -> Result<Row, CompilerError>,
) -> Result<Ty, CompilerError> {
    copy_rebinding_prepaid(ty, budget, structs, enums, effects).map(PrepaidTy::transfer)
}

pub(super) fn copy_rebinding_prepaid(
    ty: &Ty,
    budget: &dyn Budget,
    structs: impl FnMut(super::StructId) -> Result<super::StructId, CompilerError>,
    enums: impl FnMut(super::EnumId) -> Result<super::EnumId, CompilerError>,
    mut effects: impl FnMut(&Row) -> Result<Row, CompilerError>,
) -> Result<PrepaidTy, CompilerError> {
    let value = rebuild_nominals(
        ty,
        &Controlled(budget),
        |ty| Ok(Rewrite::Descend(ty)),
        structs,
        enums,
        &mut effects,
        Ok,
    )?;
    budget.poll()?;
    Ok(value)
}

pub(super) fn rebuild_nominals<'ty, M: Producer>(
    ty: &'ty Ty,
    meter: &M,
    mut rewrite: impl FnMut(&'ty Ty) -> Result<Rewrite<'ty>, M::Error>,
    mut structs: impl FnMut(super::StructId) -> Result<super::StructId, M::Error>,
    mut enums: impl FnMut(super::EnumId) -> Result<super::EnumId, M::Error>,
    mut rows: impl FnMut(&Row) -> Result<Row, M::Error>,
    mut finish: impl FnMut(PrepaidTy) -> Result<PrepaidTy, M::Error>,
) -> Result<PrepaidTy, M::Error> {
    meter.work(1)?;
    let ty = match rewrite(ty)? {
        Rewrite::Replace(value) => return Ok(value),
        Rewrite::Descend(value) => value,
    };
    meter.nodes(1)?;
    if let Some(value) = prepaid_leaf(ty, meter)? {
        return finish(value);
    }
    let mut pending = PrepaidWorkspace::new_for(meter)?;
    let mut completed = PrepaidWorkspace::new_for(meter)?;
    let result = (|| {
        schedule_build(meter, &mut pending, ty, 0)?;
        while !pending.is_empty() {
            let step = pending.pop(meter)?.expect("a pending type step");
            match step {
                Build::Enter(original) => {
                    meter.work(1)?;
                    let ty = match rewrite(original)? {
                        Rewrite::Replace(value) => {
                            completed.push_prepaid_ty(meter, value)?;
                            continue;
                        }
                        Rewrite::Descend(value) => value,
                    };
                    meter.nodes(1)?;
                    if let Some(value) = prepaid_leaf(ty, meter)? {
                        completed.push_prepaid_ty(meter, finish(value)?)?;
                    } else {
                        schedule_build(meter, &mut pending, ty, completed.len())?;
                    }
                }
                Build::Finish(original, start) => {
                    meter.work(1)?;
                    let retirement = PrepaidTy::reserve(meter)?;
                    let value = match original {
                        Ty::Tuple(_) => Ty::Tuple(split_completed(meter, &mut completed, start)?),
                        Ty::List(_) => {
                            Ty::List(boxed_completed(meter, &mut completed, "list element")?)
                        }
                        Ty::Set(_) => {
                            Ty::Set(boxed_completed(meter, &mut completed, "set element")?)
                        }
                        Ty::Deque(_) => {
                            Ty::Deque(boxed_completed(meter, &mut completed, "deque element")?)
                        }
                        Ty::Heap(_) => {
                            Ty::Heap(boxed_completed(meter, &mut completed, "heap element")?)
                        }
                        Ty::Task(_) => {
                            Ty::Task(boxed_completed(meter, &mut completed, "task result")?)
                        }
                        Ty::Chan(_) => {
                            Ty::Chan(boxed_completed(meter, &mut completed, "channel element")?)
                        }
                        Ty::Map(_, _) => {
                            let value = completed.pop(meter)?.expect("map value");
                            let key = completed.pop(meter)?.expect("map key");
                            Ty::Map(meter.box_prepaid_ty(key)?, meter.box_prepaid_ty(value)?)
                        }
                        Ty::Fn(_, _, row) => {
                            let row = rows(row)?;
                            charge_row(&row, meter)?;
                            let result_ty = completed.pop(meter)?.expect("function result");
                            Ty::Fn(
                                split_completed(meter, &mut completed, start)?,
                                meter.box_prepaid_ty(result_ty)?,
                                row,
                            )
                        }
                        Ty::Struct(id, _) => Ty::Struct(
                            structs(*id)?,
                            split_completed(meter, &mut completed, start)?,
                        ),
                        Ty::Enum(id, _) => {
                            Ty::Enum(enums(*id)?, split_completed(meter, &mut completed, start)?)
                        }
                        Ty::Int
                        | Ty::Float
                        | Ty::Fixed(_)
                        | Ty::Raw(_)
                        | Ty::Bool
                        | Ty::Str
                        | Ty::Bytes
                        | Ty::Never
                        | Ty::Error
                        | Ty::Param(_)
                        | Ty::Var(_) => unreachable!("leaf types finish on entry"),
                    };
                    completed.push_prepaid_ty(meter, finish(retirement.write(value))?)?;
                }
            }
        }
        assert_eq!(completed.len(), 1);
        let output = completed.pop(meter)?.expect("rebuilt type");
        meter.poll()?;
        Ok(output)
    })();
    let result = completed.finish_prepaid_ty(meter, result);
    pending.finish_prepaid_ty(meter, result)
}

pub(super) fn equal<M: Producer>(left: &Ty, right: &Ty, meter: &M) -> Result<bool, M::Error> {
    compare(left, right, meter, false)
}

/// Equality where an error type matches anything.
pub(super) fn agree<M: Producer>(left: &Ty, right: &Ty, meter: &M) -> Result<bool, M::Error> {
    compare(left, right, meter, true)
}

pub(super) fn write<M: Producer>(
    ty: &Ty,
    names: &dyn TypeNames,
    meter: &M,
) -> Result<PrepaidText, M::Error> {
    let printed = PrepaidText::empty(meter)?;
    write_to(ty, names, meter, printed)
}

pub(super) fn write_to<M: Producer>(
    ty: &Ty,
    names: &dyn TypeNames,
    meter: &M,
    mut printed: PrepaidText,
) -> Result<PrepaidText, M::Error> {
    let mut text_capacity = 0;
    let mut pending = PrepaidWorkspace::new_for(meter)?;
    let result = (|| {
        pending.frame(meter, || Print::Type(ty))?;
        while !pending.is_empty() {
            let step = pending.pop(meter)?.expect("a pending display step");
            let ty = match step {
                Print::Text(text) => {
                    meter.append(printed.as_mut(), &mut text_capacity, text)?;
                    continue;
                }
                Print::Row(text) => {
                    meter.append(printed.as_mut(), &mut text_capacity, &text)?;
                    meter.work(1)?;
                    continue;
                }
                Print::Type(ty) => ty,
            };
            meter.work(1)?;
            match ty {
                Ty::Int => meter.append(printed.as_mut(), &mut text_capacity, "Int")?,
                Ty::Float => meter.append(printed.as_mut(), &mut text_capacity, "Float")?,
                Ty::Fixed(kind) => {
                    meter.append(printed.as_mut(), &mut text_capacity, kind.name())?
                }
                Ty::Raw(kind) => meter.append(printed.as_mut(), &mut text_capacity, kind.name())?,
                Ty::Bool => meter.append(printed.as_mut(), &mut text_capacity, "Bool")?,
                Ty::Str => meter.append(printed.as_mut(), &mut text_capacity, "String")?,
                Ty::Bytes => meter.append(printed.as_mut(), &mut text_capacity, "Bytes")?,
                Ty::Never => meter.append(printed.as_mut(), &mut text_capacity, "Never")?,
                Ty::Error => meter.append(printed.as_mut(), &mut text_capacity, "{error}")?,
                Ty::Var(_) => meter.append(printed.as_mut(), &mut text_capacity, "_")?,
                Ty::Param(index) => {
                    print_param(*index, names, meter, &mut printed, &mut text_capacity)?
                }
                Ty::Tuple(items) => {
                    meter.append(printed.as_mut(), &mut text_capacity, "(")?;
                    pending.frame(meter, || Print::Text(")"))?;
                    separated(meter, &mut pending, items)?;
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => {
                    meter.append(printed.as_mut(), &mut text_capacity, unary_opening(ty))?;
                    pending.frame(meter, || Print::Text(">"))?;
                    pending.frame(meter, || Print::Type(inner))?;
                }
                Ty::Map(key, value) => {
                    meter.append(printed.as_mut(), &mut text_capacity, "Map<")?;
                    pending.frame(meter, || Print::Text(">"))?;
                    pending.frame(meter, || Print::Type(value))?;
                    pending.frame(meter, || Print::Text(", "))?;
                    pending.frame(meter, || Print::Type(key))?;
                }
                Ty::Fn(params, result, row) => {
                    meter.append(printed.as_mut(), &mut text_capacity, "fn(")?;
                    meter.work(1)?;
                    if let Row::Uses(row) = row
                        && !row.is_free()
                    {
                        let text = row_text(names, row, meter)?;
                        pending.frame(meter, || Print::Row(text))?;
                    }
                    if !result.is_unit() {
                        pending.frame(meter, || Print::Type(result))?;
                        pending.frame(meter, || Print::Text(" -> "))?;
                    }
                    pending.frame(meter, || Print::Text(")"))?;
                    separated(meter, &mut pending, params)?;
                }
                Ty::Struct(id, args) => print_nominal(
                    names.struct_name(*id),
                    args,
                    meter,
                    &mut printed,
                    &mut text_capacity,
                    &mut pending,
                )?,
                Ty::Enum(id, args) => print_nominal(
                    names.enum_name(*id),
                    args,
                    meter,
                    &mut printed,
                    &mut text_capacity,
                    &mut pending,
                )?,
            }
        }
        meter.poll()?;
        Ok(printed)
    })();
    pending.finish_prepaid_text(meter, result)
}

pub(super) fn retirement_work(ty: &Ty, budget: &dyn Budget) -> Result<u64, CompilerError> {
    let work = retirement_work_for(ty, &Controlled(budget))?;
    u64::try_from(work).map_err(|_| budget.overflow_error())
}

pub(super) fn retirement_work_for<M: Producer>(ty: &Ty, meter: &M) -> Result<usize, M::Error> {
    if matches!(
        ty,
        Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Str
            | Ty::Bytes
            | Ty::Never
            | Ty::Error
            | Ty::Param(_)
            | Ty::Var(_)
    ) {
        meter.work(1)?;
        meter.poll()?;
        return Ok(1);
    }
    let mut pending = PrepaidWorkspace::new_for(meter)?;
    let result = (|| {
        pending.frame(meter, || ty)?;
        let mut work = 0;
        while !pending.is_empty() {
            let ty = pending.pop(meter)?.expect("a pending type retirement");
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
                Ty::Map(_, _) => 2,
                Ty::Fn(_, _, row) => 2 + row.retirement_work(),
                _ => 0,
            };
            // Retirement visits each owned type and releases each Box/Vec container.
            work = meter.add(work, 1 + containers)?;
            for child in ty.children().rev() {
                meter.work(1)?;
                pending.frame(meter, || child)?;
            }
        }
        meter.poll()?;
        Ok(work)
    })();
    pending.finish(meter, result)
}

fn prepaid_leaf<M: Producer>(ty: &Ty, meter: &M) -> Result<Option<PrepaidTy>, M::Error> {
    let make = || match ty {
        Ty::Int => Ty::Int,
        Ty::Float => Ty::Float,
        Ty::Fixed(kind) => Ty::Fixed(*kind),
        Ty::Raw(kind) => Ty::Raw(*kind),
        Ty::Bool => Ty::Bool,
        Ty::Str => Ty::Str,
        Ty::Bytes => Ty::Bytes,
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
        | Ty::Fn(..)
        | Ty::Task(_)
        | Ty::Chan(_)
        | Ty::Struct(_, _)
        | Ty::Enum(_, _) => unreachable!("a composite type is not a leaf"),
    };
    if matches!(
        ty,
        Ty::Tuple(_)
            | Ty::List(_)
            | Ty::Map(_, _)
            | Ty::Set(_)
            | Ty::Deque(_)
            | Ty::Heap(_)
            | Ty::Fn(..)
            | Ty::Task(_)
            | Ty::Chan(_)
            | Ty::Struct(_, _)
            | Ty::Enum(_, _)
    ) {
        Ok(None)
    } else {
        PrepaidTy::new(meter, make).map(Some)
    }
}

fn schedule_build<'pending, M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<Build<'pending>>,
    ty: &'pending Ty,
    start: usize,
) -> Result<(), M::Error> {
    pending.frame(meter, || Build::Finish(ty, start))?;
    for child in ty.children().rev() {
        meter.work(1)?;
        pending.frame(meter, || Build::Enter(child))?;
    }
    Ok(())
}

fn split_completed<M: Producer>(
    meter: &M,
    completed: &mut PrepaidWorkspace<PrepaidTy>,
    start: usize,
) -> Result<Vec<Ty>, M::Error> {
    let count = completed.len() - start;
    meter.prepay_retirement(1)?;
    let mut output = Vec::new();
    meter.grow(&mut output, &mut 0, count)?;
    output.extend(completed.drain_from(meter, start)?.map(PrepaidTy::transfer));
    meter.poll()?;
    Ok(output)
}

fn boxed_completed<M: Producer>(
    meter: &M,
    completed: &mut PrepaidWorkspace<PrepaidTy>,
    what: &'static str,
) -> Result<Box<Ty>, M::Error> {
    meter.box_prepaid_ty(completed.pop(meter)?.expect(what))
}

fn charge_row<M: Producer>(row: &Row, meter: &M) -> Result<(), M::Error> {
    meter.work(row.work())?;
    if row.retirement_work() != 0 {
        meter.nodes(1)?;
        meter.prepay_retirement(row.retirement_work())?;
    }
    Ok(())
}

fn compare<M: Producer>(left: &Ty, right: &Ty, meter: &M, lenient: bool) -> Result<bool, M::Error> {
    let mut pending = PrepaidWorkspace::new_for(meter)?;
    let result = (|| {
        pending.frame(meter, || (left, right))?;
        while !pending.is_empty() {
            let (left, right) = pending.pop(meter)?.expect("a pending type pair");
            meter.work(2)?;
            match (left, right) {
                (Ty::Fixed(left), Ty::Fixed(right)) if left == right => {}
                (Ty::Raw(left), Ty::Raw(right)) if left == right => {}
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Error, _) | (_, Ty::Error) if lenient => {}
                (Ty::Param(left), Ty::Param(right)) | (Ty::Var(left), Ty::Var(right))
                    if left == right => {}
                (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
                    schedule_pairs(meter, &mut pending, left, right)?;
                }
                (Ty::Struct(left_id, left), Ty::Struct(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    schedule_pairs(meter, &mut pending, left, right)?;
                }
                (Ty::Enum(left_id, left), Ty::Enum(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    schedule_pairs(meter, &mut pending, left, right)?;
                }
                (
                    Ty::Fn(left, left_return_type, left_row),
                    Ty::Fn(right, right_return_type, right_row),
                ) if left.len() == right.len() => {
                    meter.work(left_row.work())?;
                    if left_row != right_row {
                        return Ok(false);
                    }
                    pending.frame(meter, || {
                        (left_return_type.as_ref(), right_return_type.as_ref())
                    })?;
                    schedule_pairs(meter, &mut pending, left, right)?;
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right))
                | (Ty::Task(left), Ty::Task(right))
                | (Ty::Chan(left), Ty::Chan(right)) => {
                    pending.frame(meter, || (left.as_ref(), right.as_ref()))?;
                }
                (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                    pending.frame(meter, || (left_value.as_ref(), right_value.as_ref()))?;
                    pending.frame(meter, || (left_key.as_ref(), right_key.as_ref()))?;
                }
                _ => return Ok(false),
            }
        }
        meter.poll()?;
        Ok(true)
    })();
    pending.finish(meter, result)
}

fn print_param<M: Producer>(
    index: u32,
    names: &dyn TypeNames,
    meter: &M,
    printed: &mut PrepaidText,
    text_capacity: &mut u64,
) -> Result<(), M::Error> {
    meter.work(1)?;
    match names.param_name(index) {
        Some(name) => meter.append(printed.as_mut(), text_capacity, name)?,
        None => {
            let name = anonymous_param(index, meter)?;
            let appended = meter.append(printed.as_mut(), text_capacity, name.as_str());
            name.finish(meter, appended)?;
        }
    }
    Ok(())
}

fn separated<'pending, M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<Print<'pending>>,
    types: &'pending [Ty],
) -> Result<(), M::Error> {
    for (index, ty) in types.iter().enumerate().rev() {
        meter.work(1)?;
        pending.frame(meter, || Print::Type(ty))?;
        if index > 0 {
            pending.frame(meter, || Print::Text(", "))?;
        }
    }
    Ok(())
}

fn unary_opening(ty: &Ty) -> &'static str {
    match ty {
        Ty::List(_) => "List<",
        Ty::Set(_) => "Set<",
        Ty::Deque(_) => "Deque<",
        Ty::Heap(_) => "Heap<",
        Ty::Task(_) => "Task<",
        Ty::Chan(_) => "Channel<",
        _ => unreachable!("a unary type"),
    }
}

/// ` uses io`, or ` uses (fs, io)` for more than one, sorted by path.
fn row_text<M: Producer>(
    names: &dyn TypeNames,
    row: &EffectRow,
    meter: &M,
) -> Result<String, M::Error> {
    let effects = row.effects();
    let mut paths = Vec::new();
    let mut key_bytes = 0;
    meter.grow(&mut paths, &mut 0, effects.len())?;
    for &effect in effects {
        meter.work(1)?;
        let path = names.effect_path(effect);
        key_bytes = meter.add(key_bytes, path.len())?;
        paths.push(path);
    }
    meter.sort(paths.len(), key_bytes)?;
    paths.sort_unstable();
    meter.prepay_retirement(1)?;
    let mut text = String::new();
    let mut capacity = 0;
    meter.append(&mut text, &mut capacity, " uses ")?;
    if paths.len() > 1 {
        meter.append(&mut text, &mut capacity, "(")?;
    }
    for (index, path) in paths.iter().enumerate() {
        meter.work(1)?;
        if index != 0 {
            meter.append(&mut text, &mut capacity, ", ")?;
        }
        meter.append(&mut text, &mut capacity, path)?;
    }
    if paths.len() > 1 {
        meter.append(&mut text, &mut capacity, ")")?;
    }
    meter.work(paths.len())?;
    Ok(text)
}

fn print_nominal<'ty, M: Producer>(
    name: &str,
    args: &'ty [Ty],
    meter: &M,
    printed: &mut PrepaidText,
    text_capacity: &mut u64,
    pending: &mut PrepaidWorkspace<Print<'ty>>,
) -> Result<(), M::Error> {
    meter.work(1)?;
    meter.append(printed.as_mut(), text_capacity, name)?;
    if !args.is_empty() {
        meter.append(printed.as_mut(), text_capacity, "<")?;
        pending.frame(meter, || Print::Text(">"))?;
        separated(meter, pending, args)?;
    }
    Ok(())
}

fn schedule_pairs<'pending, M: Producer>(
    meter: &M,
    pending: &mut PrepaidWorkspace<(&'pending Ty, &'pending Ty)>,
    left: &'pending [Ty],
    right: &'pending [Ty],
) -> Result<(), M::Error> {
    for pair in left.iter().zip(right).rev() {
        meter.work(2)?;
        pending.frame(meter, || pair)?;
    }
    Ok(())
}

fn anonymous_param<M: Producer>(index: u32, meter: &M) -> Result<PrepaidText, M::Error> {
    const LETTERS: [&str; 7] = ["T", "U", "V", "W", "X", "Y", "Z"];
    meter.work(1)?;
    match LETTERS.get(index as usize) {
        Some(letter) => {
            let mut output = PrepaidText::empty(meter)?;
            meter.append(output.as_mut(), &mut 0, letter)?;
            Ok(output)
        }
        None => {
            meter.work(1)?;
            PrepaidText::formatted(meter, format_args!("T{index}"))
        }
    }
}
