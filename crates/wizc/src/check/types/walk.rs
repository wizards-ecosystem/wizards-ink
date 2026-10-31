use super::materialize::{Controlled, Ordinary, PrepaidText, PrepaidWorkspace, Producer, ordinary};
use super::{EffectRow, Row, Ty, TypeNames};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

pub(super) enum Rewrite<'a> {
    Descend(&'a Ty),
    Replace(PrepaidTy),
}

impl Rewrite<'_> {
    pub(super) fn materialized_error<M: Producer>(materializer: &M) -> Result<Self, M::Error> {
        PrepaidTy::new(materializer, || Ty::Error).map(Self::Replace)
    }

    pub(super) fn prepaid(value: PrepaidTy) -> Self {
        Self::Replace(value)
    }
}

pub(super) enum Build<'a> {
    Enter(&'a Ty),
    Finish(&'a Ty, usize),
}

#[must_use]
pub(in crate::check) struct PrepaidTy(Ty);

struct TyPermit;

impl TyPermit {
    fn write(self, value: Ty) -> PrepaidTy {
        PrepaidTy(value)
    }
}

impl PrepaidTy {
    pub(in crate::check) fn as_ref(&self) -> &Ty {
        &self.0
    }
    pub(super) fn new<M: Producer>(
        materializer: &M,
        make: impl FnOnce() -> Ty,
    ) -> Result<Self, M::Error> {
        Ok(Self::reserve(materializer)?.write(make()))
    }

    fn reserve<M: Producer>(materializer: &M) -> Result<TyPermit, M::Error> {
        materializer.prepay_retirement(1)?;
        Ok(TyPermit)
    }

    pub(in crate::check) fn transfer(self) -> Ty {
        self.0
    }

    fn finish(self) -> Ty {
        self.0
    }
}

fn prepaid_leaf<M: Producer>(ty: &Ty, materializer: &M) -> Result<Option<PrepaidTy>, M::Error> {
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
        PrepaidTy::new(materializer, make).map(Some)
    }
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
            Self::Fn(params, ret, _) => (params, Some(ret), None),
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

pub(super) fn copy<M: Producer>(ty: &Ty, materializer: &M) -> Result<Ty, M::Error> {
    rebuild_with(ty, materializer, |ty| Ok(Rewrite::Descend(ty)))
}

pub(super) fn copy_prepaid<M: Producer>(ty: &Ty, materializer: &M) -> Result<PrepaidTy, M::Error> {
    rebuild_prepaid(ty, materializer, |ty| Ok(Rewrite::Descend(ty)))
}

pub(super) fn retirement_work(ty: &Ty, budget: &dyn Budget) -> Result<u64, CompilerError> {
    let work = retirement_work_for(ty, &Controlled(budget))?;
    u64::try_from(work).map_err(|_| budget.overflow_error())
}

pub(super) fn retirement_work_for<M: Producer>(
    ty: &Ty,
    materializer: &M,
) -> Result<usize, M::Error> {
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
        materializer.work(1)?;
        materializer.poll()?;
        return Ok(1);
    }
    let mut pending = PrepaidWorkspace::new_for(materializer)?;
    let result = (|| {
        pending.frame(materializer, || ty)?;
        let mut work = 0;
        while !pending.is_empty() {
            let ty = pending
                .pop(materializer)?
                .expect("a pending type retirement");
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
            work = materializer.add(work, 1 + containers)?;
            for child in ty.children().rev() {
                materializer.work(1)?;
                pending.frame(materializer, || child)?;
            }
        }
        materializer.poll()?;
        Ok(work)
    })();
    pending.finish(materializer, result)
}

pub(super) fn instantiate<M: Producer>(
    ty: &Ty,
    args: &[Ty],
    materializer: &M,
) -> Result<Ty, M::Error> {
    rebuild_with(ty, materializer, |ty| match ty {
        Ty::Param(index) => {
            materializer.work(1)?;
            let value = match args.get(*index as usize) {
                Some(argument) => {
                    rebuild_prepaid(argument, materializer, |ty| Ok(Rewrite::Descend(ty)))?
                }
                None => {
                    materializer.nodes(1)?;
                    PrepaidTy::new(materializer, || Ty::Error)?
                }
            };
            Ok(Rewrite::prepaid(value))
        }
        _ => Ok(Rewrite::Descend(ty)),
    })
}

pub(super) fn rebuild_with<'a, M: Producer>(
    ty: &'a Ty,
    materializer: &M,
    rewrite: impl FnMut(&'a Ty) -> Result<Rewrite<'a>, M::Error>,
) -> Result<Ty, M::Error> {
    let value = rebuild_prepaid(ty, materializer, rewrite)?;
    materializer.poll()?;
    Ok(value.finish())
}

pub(super) fn rebuild_prepaid<'a, M: Producer>(
    ty: &'a Ty,
    materializer: &M,
    rewrite: impl FnMut(&'a Ty) -> Result<Rewrite<'a>, M::Error>,
) -> Result<PrepaidTy, M::Error> {
    rebuild_nominals(ty, materializer, rewrite, Ok, Ok, copy_row, Ok)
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

pub(super) fn rebuild_nominals<'a, M: Producer>(
    ty: &'a Ty,
    materializer: &M,
    mut rewrite: impl FnMut(&'a Ty) -> Result<Rewrite<'a>, M::Error>,
    mut structs: impl FnMut(super::StructId) -> Result<super::StructId, M::Error>,
    mut enums: impl FnMut(super::EnumId) -> Result<super::EnumId, M::Error>,
    mut rows: impl FnMut(&Row) -> Result<Row, M::Error>,
    mut finish: impl FnMut(PrepaidTy) -> Result<PrepaidTy, M::Error>,
) -> Result<PrepaidTy, M::Error> {
    materializer.work(1)?;
    let ty = match rewrite(ty)? {
        Rewrite::Replace(value) => return Ok(value),
        Rewrite::Descend(value) => value,
    };
    materializer.nodes(1)?;
    if let Some(value) = prepaid_leaf(ty, materializer)? {
        return finish(value);
    }
    let mut pending = PrepaidWorkspace::new_for(materializer)?;
    let mut completed = PrepaidWorkspace::new_for(materializer)?;
    let result = (|| {
        schedule_build(materializer, &mut pending, ty, 0)?;
        while !pending.is_empty() {
            let step = pending.pop(materializer)?.expect("a pending type step");
            match step {
                Build::Enter(original) => {
                    materializer.work(1)?;
                    let ty = match rewrite(original)? {
                        Rewrite::Replace(value) => {
                            completed.push_prepaid_ty(materializer, value)?;
                            continue;
                        }
                        Rewrite::Descend(value) => value,
                    };
                    materializer.nodes(1)?;
                    if let Some(value) = prepaid_leaf(ty, materializer)? {
                        completed.push_prepaid_ty(materializer, finish(value)?)?;
                    } else {
                        schedule_build(materializer, &mut pending, ty, completed.len())?;
                    }
                }
                Build::Finish(original, start) => {
                    materializer.work(1)?;
                    let retirement = PrepaidTy::reserve(materializer)?;
                    let value =
                        match original {
                            Ty::Tuple(_) => {
                                Ty::Tuple(split_completed(materializer, &mut completed, start)?)
                            }
                            Ty::List(_) => Ty::List(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("list element"),
                            )?),
                            Ty::Set(_) => Ty::Set(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("set element"),
                            )?),
                            Ty::Deque(_) => Ty::Deque(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("deque element"),
                            )?),
                            Ty::Heap(_) => Ty::Heap(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("heap element"),
                            )?),
                            Ty::Task(_) => Ty::Task(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("task result"),
                            )?),
                            Ty::Chan(_) => Ty::Chan(materializer.box_prepaid_ty(
                                completed.pop(materializer)?.expect("channel element"),
                            )?),
                            Ty::Map(_, _) => {
                                let value = completed.pop(materializer)?.expect("map value");
                                let key = completed.pop(materializer)?.expect("map key");
                                Ty::Map(
                                    materializer.box_prepaid_ty(key)?,
                                    materializer.box_prepaid_ty(value)?,
                                )
                            }
                            Ty::Fn(_, _, row) => {
                                let row = rows(row)?;
                                materializer.work(row.work())?;
                                if row.retirement_work() != 0 {
                                    materializer.nodes(1)?;
                                    materializer.prepay_retirement(row.retirement_work())?;
                                }
                                let ret = completed.pop(materializer)?.expect("function result");
                                Ty::Fn(
                                    split_completed(materializer, &mut completed, start)?,
                                    materializer.box_prepaid_ty(ret)?,
                                    row,
                                )
                            }
                            Ty::Struct(id, _) => Ty::Struct(
                                structs(*id)?,
                                split_completed(materializer, &mut completed, start)?,
                            ),
                            Ty::Enum(id, _) => Ty::Enum(
                                enums(*id)?,
                                split_completed(materializer, &mut completed, start)?,
                            ),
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
                    completed.push_prepaid_ty(materializer, finish(retirement.write(value))?)?;
                }
            }
        }
        assert_eq!(completed.len(), 1);
        let output = completed.pop(materializer)?.expect("rebuilt type");
        materializer.poll()?;
        Ok(output)
    })();
    let result = completed.finish_prepaid_ty(materializer, result);
    pending.finish_prepaid_ty(materializer, result)
}

fn split_completed<M: Producer>(
    materializer: &M,
    completed: &mut PrepaidWorkspace<PrepaidTy>,
    start: usize,
) -> Result<Vec<Ty>, M::Error> {
    let count = completed.len() - start;
    materializer.prepay_retirement(1)?;
    let mut output = Vec::new();
    materializer.grow(&mut output, &mut 0, count)?;
    output.extend(
        completed
            .drain_from(materializer, start)?
            .map(PrepaidTy::transfer),
    );
    materializer.poll()?;
    Ok(output)
}

fn schedule_build<'a, M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<Build<'a>>,
    ty: &'a Ty,
    start: usize,
) -> Result<(), M::Error> {
    pending.frame(materializer, || Build::Finish(ty, start))?;
    for child in ty.children().rev() {
        materializer.work(1)?;
        pending.frame(materializer, || Build::Enter(child))?;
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

pub(super) fn equal<M: Producer>(
    left: &Ty,
    right: &Ty,
    materializer: &M,
) -> Result<bool, M::Error> {
    compare(left, right, materializer, false)
}

/// Equality where an error type matches anything, so a type that already
/// failed draws no second diagnostic.
pub(super) fn agree<M: Producer>(
    left: &Ty,
    right: &Ty,
    materializer: &M,
) -> Result<bool, M::Error> {
    compare(left, right, materializer, true)
}

fn compare<M: Producer>(
    left: &Ty,
    right: &Ty,
    materializer: &M,
    lenient: bool,
) -> Result<bool, M::Error> {
    let mut pending = PrepaidWorkspace::new_for(materializer)?;
    let result = (|| {
        pending.frame(materializer, || (left, right))?;
        while !pending.is_empty() {
            let (left, right) = pending.pop(materializer)?.expect("a pending type pair");
            materializer.work(2)?;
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
                    schedule_pairs(materializer, &mut pending, left, right)?;
                }
                (Ty::Struct(left_id, left), Ty::Struct(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    schedule_pairs(materializer, &mut pending, left, right)?;
                }
                (Ty::Enum(left_id, left), Ty::Enum(right_id, right))
                    if left_id == right_id && left.len() == right.len() =>
                {
                    schedule_pairs(materializer, &mut pending, left, right)?;
                }
                (Ty::Fn(left, left_ret, left_row), Ty::Fn(right, right_ret, right_row))
                    if left.len() == right.len() =>
                {
                    materializer.work(left_row.work())?;
                    if left_row != right_row {
                        return Ok(false);
                    }
                    pending.frame(materializer, || (left_ret.as_ref(), right_ret.as_ref()))?;
                    schedule_pairs(materializer, &mut pending, left, right)?;
                }
                (Ty::List(left), Ty::List(right))
                | (Ty::Set(left), Ty::Set(right))
                | (Ty::Deque(left), Ty::Deque(right))
                | (Ty::Heap(left), Ty::Heap(right))
                | (Ty::Task(left), Ty::Task(right))
                | (Ty::Chan(left), Ty::Chan(right)) => {
                    pending.frame(materializer, || (left.as_ref(), right.as_ref()))?;
                }
                (Ty::Map(left_key, left_value), Ty::Map(right_key, right_value)) => {
                    pending.frame(materializer, || (left_value.as_ref(), right_value.as_ref()))?;
                    pending.frame(materializer, || (left_key.as_ref(), right_key.as_ref()))?;
                }
                _ => return Ok(false),
            }
        }
        materializer.poll()?;
        Ok(true)
    })();
    pending.finish(materializer, result)
}

fn schedule_pairs<'a, M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<(&'a Ty, &'a Ty)>,
    left: &'a [Ty],
    right: &'a [Ty],
) -> Result<(), M::Error> {
    for pair in left.iter().zip(right).rev() {
        materializer.work(2)?;
        pending.frame(materializer, || pair)?;
    }
    Ok(())
}

pub(super) enum Print<'a> {
    Type(&'a Ty),
    Text(&'static str),
    /// A function type's written row, rendered as its `uses` clause.
    Row(String),
}

/// ` uses io`, or ` uses (fs, io)` for more than one: the row's canonical
/// members sorted by path.
fn row_text<M: Producer>(
    names: &dyn TypeNames,
    row: &EffectRow,
    materializer: &M,
) -> Result<String, M::Error> {
    let effects = row.effects();
    let mut paths = Vec::new();
    let mut key_bytes = 0;
    materializer.grow(&mut paths, &mut 0, effects.len())?;
    for &effect in effects {
        materializer.work(1)?;
        let path = names.effect_path(effect);
        key_bytes = materializer.add(key_bytes, path.len())?;
        paths.push(path);
    }
    materializer.sort(paths.len(), key_bytes)?;
    paths.sort_unstable();
    materializer.prepay_retirement(1)?;
    let mut text = String::new();
    let mut capacity = 0;
    materializer.append(&mut text, &mut capacity, " uses ")?;
    if paths.len() > 1 {
        materializer.append(&mut text, &mut capacity, "(")?;
    }
    for (index, path) in paths.iter().enumerate() {
        materializer.work(1)?;
        if index != 0 {
            materializer.append(&mut text, &mut capacity, ", ")?;
        }
        materializer.append(&mut text, &mut capacity, path)?;
    }
    if paths.len() > 1 {
        materializer.append(&mut text, &mut capacity, ")")?;
    }
    materializer.work(paths.len())?;
    Ok(text)
}

fn separated<'a, M: Producer>(
    materializer: &M,
    pending: &mut PrepaidWorkspace<Print<'a>>,
    types: &'a [Ty],
) -> Result<(), M::Error> {
    for (index, ty) in types.iter().enumerate().rev() {
        materializer.work(1)?;
        pending.frame(materializer, || Print::Type(ty))?;
        if index > 0 {
            pending.frame(materializer, || Print::Text(", "))?;
        }
    }
    Ok(())
}

pub(super) fn write<M: Producer>(
    ty: &Ty,
    names: &dyn TypeNames,
    materializer: &M,
) -> Result<PrepaidText, M::Error> {
    let out = PrepaidText::empty(materializer)?;
    write_to(ty, names, materializer, out)
}

pub(super) fn write_to<M: Producer>(
    ty: &Ty,
    names: &dyn TypeNames,
    materializer: &M,
    mut out: PrepaidText,
) -> Result<PrepaidText, M::Error> {
    let mut text_capacity = 0;
    let mut pending = PrepaidWorkspace::new_for(materializer)?;
    let result = (|| {
        pending.frame(materializer, || Print::Type(ty))?;
        while !pending.is_empty() {
            let step = pending.pop(materializer)?.expect("a pending display step");
            let ty = match step {
                Print::Text(text) => {
                    materializer.append(out.as_mut(), &mut text_capacity, text)?;
                    continue;
                }
                Print::Row(text) => {
                    materializer.append(out.as_mut(), &mut text_capacity, &text)?;
                    materializer.work(1)?;
                    continue;
                }
                Print::Type(ty) => ty,
            };
            materializer.work(1)?;
            match ty {
                Ty::Int => materializer.append(out.as_mut(), &mut text_capacity, "Int")?,
                Ty::Float => materializer.append(out.as_mut(), &mut text_capacity, "Float")?,
                Ty::Fixed(kind) => {
                    materializer.append(out.as_mut(), &mut text_capacity, kind.name())?
                }
                Ty::Raw(kind) => {
                    materializer.append(out.as_mut(), &mut text_capacity, kind.name())?
                }
                Ty::Bool => materializer.append(out.as_mut(), &mut text_capacity, "Bool")?,
                Ty::Str => materializer.append(out.as_mut(), &mut text_capacity, "String")?,
                Ty::Bytes => materializer.append(out.as_mut(), &mut text_capacity, "Bytes")?,
                Ty::Never => materializer.append(out.as_mut(), &mut text_capacity, "Never")?,
                Ty::Error => materializer.append(out.as_mut(), &mut text_capacity, "{error}")?,
                Ty::Var(_) => materializer.append(out.as_mut(), &mut text_capacity, "_")?,
                Ty::Param(index) => {
                    materializer.work(1)?;
                    match names.param_name(*index) {
                        Some(name) => {
                            materializer.append(out.as_mut(), &mut text_capacity, name)?
                        }
                        None => {
                            let name = anonymous_param(*index, materializer)?;
                            let appended = materializer.append(
                                out.as_mut(),
                                &mut text_capacity,
                                name.as_str(),
                            );
                            name.finish(materializer, appended)?;
                        }
                    }
                }
                Ty::Tuple(items) => {
                    materializer.append(out.as_mut(), &mut text_capacity, "(")?;
                    pending.frame(materializer, || Print::Text(")"))?;
                    separated(materializer, &mut pending, items)?;
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => {
                    materializer.append(
                        out.as_mut(),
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
                    pending.frame(materializer, || Print::Text(">"))?;
                    pending.frame(materializer, || Print::Type(inner))?;
                }
                Ty::Map(key, value) => {
                    materializer.append(out.as_mut(), &mut text_capacity, "Map<")?;
                    pending.frame(materializer, || Print::Text(">"))?;
                    pending.frame(materializer, || Print::Type(value))?;
                    pending.frame(materializer, || Print::Text(", "))?;
                    pending.frame(materializer, || Print::Type(key))?;
                }
                Ty::Fn(params, ret, row) => {
                    materializer.append(out.as_mut(), &mut text_capacity, "fn(")?;
                    materializer.work(1)?;
                    if let Row::Uses(row) = row
                        && !row.is_free()
                    {
                        let text = row_text(names, row, materializer)?;
                        pending.frame(materializer, || Print::Row(text))?;
                    }
                    if !ret.is_unit() {
                        pending.frame(materializer, || Print::Type(ret))?;
                        pending.frame(materializer, || Print::Text(" -> "))?;
                    }
                    pending.frame(materializer, || Print::Text(")"))?;
                    separated(materializer, &mut pending, params)?;
                }
                Ty::Struct(id, args) => {
                    materializer.work(1)?;
                    materializer.append(
                        out.as_mut(),
                        &mut text_capacity,
                        names.struct_name(*id),
                    )?;
                    if !args.is_empty() {
                        materializer.append(out.as_mut(), &mut text_capacity, "<")?;
                        pending.frame(materializer, || Print::Text(">"))?;
                        separated(materializer, &mut pending, args)?;
                    }
                }
                Ty::Enum(id, args) => {
                    materializer.work(1)?;
                    materializer.append(out.as_mut(), &mut text_capacity, names.enum_name(*id))?;
                    if !args.is_empty() {
                        materializer.append(out.as_mut(), &mut text_capacity, "<")?;
                        pending.frame(materializer, || Print::Text(">"))?;
                        separated(materializer, &mut pending, args)?;
                    }
                }
            }
        }
        materializer.poll()?;
        Ok(out)
    })();
    pending.finish_prepaid_text(materializer, result)
}

fn anonymous_param<M: Producer>(index: u32, materializer: &M) -> Result<PrepaidText, M::Error> {
    const LETTERS: [&str; 7] = ["T", "U", "V", "W", "X", "Y", "Z"];
    materializer.work(1)?;
    match LETTERS.get(index as usize) {
        Some(letter) => {
            let mut output = PrepaidText::empty(materializer)?;
            materializer.append(output.as_mut(), &mut 0, letter)?;
            Ok(output)
        }
        None => {
            materializer.work(1)?;
            PrepaidText::formatted(materializer, format_args!("T{index}"))
        }
    }
}
