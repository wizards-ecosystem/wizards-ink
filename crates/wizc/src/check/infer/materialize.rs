mod expressions;
mod patterns;

pub(super) use expressions::{copy_arg, copy_args, copy_arms, copy_expr_kind, copy_name};
pub(super) use patterns::{copy_pat_args, copy_pat_kind};

use crate::check::types::{EnumId, Row, StructId, Ty};
use crate::check::world::{ValueDef, World};
use crate::compiler_control::LOGICAL_SLOT_BYTES;
use crate::compiler_control::allocation::prepare_box;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{Prepaid, RetirementPermit, reserve_vec};
use crate::numeric::{FloatKind, IntKind};

use super::CheckResult;

pub(super) fn copy_value_def(budget: &dyn Budget, value: &ValueDef) -> CheckResult<ValueDef> {
    record(budget)?;
    Ok(match value {
        ValueDef::Fns(values) => ValueDef::Fns(values.copy_in(budget)?),
        ValueDef::Const(id) => ValueDef::Const(*id),
        ValueDef::Builtins(values) => {
            ValueDef::Builtins(sequence(budget, values, |value| Ok(*value))?)
        }
        ValueDef::Variant(id, variant) => ValueDef::Variant(*id, *variant),
    })
}

pub(super) fn copy_function_value(
    budget: &dyn Budget,
    functions: &crate::check::world::FunctionSet,
) -> CheckResult<ValueDef> {
    record(budget)?;
    Ok(ValueDef::Fns(functions.copy_in(budget)?))
}

pub(super) fn copy_optional_ty(budget: &dyn Budget, value: Option<&Ty>) -> CheckResult<Option<Ty>> {
    budget.work(1)?;
    value.map(|value| value.copy_in(budget)).transpose()
}

pub(super) fn param_type(budget: &dyn Budget, index: u32) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Param(index))
}

pub(super) fn float_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Float)
}

pub(super) fn integer_type(budget: &dyn Budget, kind: IntKind) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::integer(kind))
}

pub(super) fn raw_type(budget: &dyn Budget, kind: FloatKind) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Raw(kind))
}

pub(super) fn bool_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Bool)
}

pub(super) fn str_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Str)
}

pub(super) fn never_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Never)
}

pub(super) fn error_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Error)
}

pub(super) fn unit_type(budget: &dyn Budget) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let values = empty_type_arguments(budget)?;
    Ok(owner.create(|| Ty::Tuple(values.into_inner())).into_inner())
}

pub(super) fn empty_struct_type(budget: &dyn Budget, id: StructId) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let args = empty_type_arguments(budget)?;
    Ok(owner
        .create(|| Ty::Struct(id, args.into_inner()))
        .into_inner())
}

pub(super) fn list_of(budget: &dyn Budget, value: Ty) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let value = boxed(budget, value)?;
    Ok(owner.create(|| Ty::List(value)).into_inner())
}

pub(super) fn map_of(budget: &dyn Budget, key: Ty, value: Ty) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let key = boxed(budget, key)?;
    let value = boxed(budget, value)?;
    Ok(owner.create(|| Ty::Map(key, value)).into_inner())
}

pub(super) fn task_of(budget: &dyn Budget, value: Ty) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let value = boxed(budget, value)?;
    Ok(owner.create(|| Ty::Task(value)).into_inner())
}

/// A dictionary slot, a tuple of its conformance's index and own dictionaries; only the first element is typed.
pub(super) fn dictionary_type(budget: &dyn Budget) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    let index = int_type(budget)?;
    budget.nodes(1)?;
    let mut parts = RetirementPermit::new(budget, 1)?.create(Vec::new);
    reserve_vec(budget, parts.as_mut(), &mut 0, 1)?;
    budget.work(1)?;
    parts.as_mut().push(index);
    budget.poll()?;
    Ok(owner.create(|| Ty::Tuple(parts.into_inner())).into_inner())
}

pub(super) fn int_type(budget: &dyn Budget) -> CheckResult<Ty> {
    scalar_type(budget, || Ty::Int)
}

pub(super) fn tuple_type(budget: &dyn Budget, values: Vec<Ty>) -> CheckResult<Ty> {
    Ok(type_owner(budget)?
        .create(|| Ty::Tuple(values))
        .into_inner())
}

pub(super) fn struct_type(budget: &dyn Budget, id: StructId, args: Vec<Ty>) -> CheckResult<Ty> {
    Ok(type_owner(budget)?
        .create(|| Ty::Struct(id, args))
        .into_inner())
}

pub(super) fn option_of(budget: &dyn Budget, id: EnumId, value: Ty) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    budget.nodes(1)?;
    let mut args = RetirementPermit::new(budget, 1)?.create(Vec::new);
    reserve_vec(budget, args.as_mut(), &mut 0, 1)?;
    budget.work(1)?;
    args.as_mut().push(value);
    budget.poll()?;
    Ok(owner
        .create(|| Ty::Enum(id, args.into_inner()))
        .into_inner())
}

pub(super) fn result_of(budget: &dyn Budget, id: EnumId, ok: Ty, err: Ty) -> CheckResult<Ty> {
    let owner = type_owner(budget)?;
    budget.nodes(1)?;
    let mut args = RetirementPermit::new(budget, 1)?.create(Vec::new);
    reserve_vec(budget, args.as_mut(), &mut 0, 2)?;
    budget.work(2)?;
    args.as_mut().push(ok);
    args.as_mut().push(err);
    budget.poll()?;
    Ok(owner
        .create(|| Ty::Enum(id, args.into_inner()))
        .into_inner())
}

pub(super) fn variant_value_type(
    budget: &dyn Budget,
    world: &World,
    id: EnumId,
    variant: u32,
    args: &[Ty],
) -> CheckResult<Ty> {
    budget.work(1)?;
    let info = world.enum_info(id);
    let payload = &info.variants[variant as usize].1;
    let result = enum_type(budget, id, copy_tys(budget, args)?)?;
    if payload.is_empty() {
        Ok(result)
    } else {
        let payload = instantiate_tys(budget, payload, args)?;
        function_type(budget, payload, result, Row::free())
    }
}

pub(super) fn copy_tys(budget: &dyn Budget, values: &[Ty]) -> CheckResult<Vec<Ty>> {
    sequence(budget, values, |value| value.copy_in(budget))
}

pub(super) fn instantiate_tys(
    budget: &dyn Budget,
    values: &[Ty],
    args: &[Ty],
) -> CheckResult<Vec<Ty>> {
    sequence(budget, values, |value| value.instantiate_in(args, budget))
}

pub(super) fn sequence<T, U>(
    budget: &dyn Budget,
    values: &[T],
    mut copy: impl FnMut(&T) -> CheckResult<U>,
) -> CheckResult<Vec<U>> {
    budget.nodes(1)?;
    let mut copies = RetirementPermit::new(budget, 1)?.create(Vec::new);
    reserve_vec(budget, copies.as_mut(), &mut 0, values.len())?;
    for value in values {
        budget.work(1)?;
        let value = copy(value)?;
        copies.as_mut().push(value);
    }
    budget.poll()?;
    Ok(copies.into_inner())
}

pub(super) fn function_type(
    budget: &dyn Budget,
    params: Vec<Ty>,
    return_type: Ty,
    row: Row,
) -> CheckResult<Ty> {
    budget.work(row.work() as u64)?;
    if row.retirement_work() != 0 {
        budget.nodes(1)?;
    }
    let owner = RetirementPermit::new(budget, 1 + row.retirement_work() as u64)?;
    let return_type = boxed(budget, return_type)?;
    Ok(owner
        .create(|| Ty::Fn(params, return_type, row))
        .into_inner())
}

pub(super) fn enum_type(budget: &dyn Budget, id: EnumId, args: Vec<Ty>) -> CheckResult<Ty> {
    Ok(type_owner(budget)?
        .create(|| Ty::Enum(id, args))
        .into_inner())
}

fn record(budget: &dyn Budget) -> CheckResult<()> {
    budget.work(1)?;
    budget.nodes(1)
}

fn scalar_type(budget: &dyn Budget, make: impl FnOnce() -> Ty) -> CheckResult<Ty> {
    Ok(type_owner(budget)?.create(make).into_inner())
}

fn type_owner(budget: &dyn Budget) -> CheckResult<RetirementPermit> {
    record(budget)?;
    RetirementPermit::new(budget, 1)
}

fn empty_type_arguments(budget: &dyn Budget) -> CheckResult<Prepaid<Vec<Ty>>> {
    budget.nodes(1)?;
    Ok(RetirementPermit::new(budget, 1)?.create(Vec::new))
}

fn boxed(budget: &dyn Budget, value: Ty) -> CheckResult<Box<Ty>> {
    budget.storage(LOGICAL_SLOT_BYTES)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let reservation = prepare_box(budget)?;
    Ok(owner.create(|| reservation.write(value)).into_inner())
}

#[cfg(test)]
mod tests;
