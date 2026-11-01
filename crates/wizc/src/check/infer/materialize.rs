mod patterns;

pub(super) use patterns::{copy_pat_args, copy_pat_kind};

use crate::ast::{self, ExprKind, StrPart};
use crate::check::transaction::retire;
use crate::check::types::{EnumId, Row, StructId, Ty};
use crate::check::world::{UfcsCandidates, ValueDef, World};
use crate::check::{ArgSource, CallTarget};
use crate::compiler_control::allocation::prepare_box;
use crate::compiler_control::materialize::{
    Budget, Prepaid, RetirementPermit, copy_text, reserve_next, reserve_vec,
};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};
use crate::numeric::{FloatKind, IntKind};

use super::CheckResult;
use super::probes::ProbeOutcome;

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

pub(super) fn without_arg(
    budget: &dyn Budget,
    values: Vec<ast::Arg>,
    excluded: usize,
) -> CheckResult<Vec<ast::Arg>> {
    let mut output = Vec::new();
    let count = values.len() - usize::from(excluded < values.len());
    reserve_vec(budget, &mut output, &mut 0, count)?;
    for (index, value) in values.into_iter().enumerate() {
        budget.work(1)?;
        if index != excluded {
            output.push(value);
        }
    }
    Ok(output)
}

pub(super) fn copy_optional_ty(budget: &dyn Budget, value: Option<&Ty>) -> CheckResult<Option<Ty>> {
    budget.work(1)?;
    value.map(|value| value.copy_in(budget)).transpose()
}

pub(super) fn given_args(budget: &dyn Budget, count: usize) -> CheckResult<Vec<ArgSource>> {
    let mut output = Vec::new();
    reserve_vec(budget, &mut output, &mut 0, count)?;
    for index in 0..count {
        budget.work(1)?;
        let index = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        output.push(ArgSource::Given(index));
    }
    Ok(output)
}

pub(super) fn call_targets(
    budget: &dyn Budget,
    found: UfcsCandidates,
) -> CheckResult<Vec<CallTarget>> {
    let result = (|| {
        let count = found
            .functions()
            .len()
            .checked_add(found.builtins().len())
            .ok_or_else(|| budget.overflow_error())?;
        budget.nodes(1)?;
        let mut output = RetirementPermit::new(budget, 1)?.create(Vec::new);
        reserve_vec(budget, output.as_mut(), &mut 0, count)?;
        for id in found.functions() {
            budget.work(1)?;
            budget.nodes(1)?;
            let target = RetirementPermit::new(budget, 1)?.create(|| CallTarget::Fn(*id));
            output.as_mut().push(target.into_inner());
        }
        for id in found.builtins() {
            budget.work(1)?;
            budget.nodes(1)?;
            let target = RetirementPermit::new(budget, 1)?.create(|| CallTarget::Builtin(*id));
            output.as_mut().push(target.into_inner());
        }
        Ok(output)
    })();
    match result {
        Ok(output) => {
            found.finish_in(budget, Ok(()))?;
            Ok(output.into_inner())
        }
        Err(error) => Err(retire::reject_owner(budget, found, error)),
    }
}

pub(super) fn possible_targets(
    budget: &dyn Budget,
    probes: &[(CallTarget, ProbeOutcome)],
) -> CheckResult<Vec<CallTarget>> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for (target, probe) in probes {
        budget.work(1)?;
        if probe.is_possible() {
            reserve_next(budget, &mut output, &mut capacity)?;
            budget.work(1)?;
            output.push(*target);
        }
    }
    Ok(output)
}

pub(super) fn used_bindings<'probes>(
    budget: &dyn Budget,
    probes: impl IntoIterator<Item = &'probes ProbeOutcome>,
    only_possible: bool,
) -> CheckResult<Vec<(usize, usize)>> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for probe in probes {
        budget.work(1)?;
        if only_possible && !probe.is_possible() {
            continue;
        }
        let required = output
            .len()
            .checked_add(probe.used.len())
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut output, &mut capacity, required)?;
        for binding in &probe.used {
            budget.work(1)?;
            output.push(*binding);
        }
    }
    let count = u64::try_from(output.len()).map_err(|_| budget.overflow_error())?;
    budget.work(
        count
            .checked_mul(2)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    budget.sort(
        count,
        count
            .checked_mul(16)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    output.sort_unstable();
    let mut retained = 0;
    for index in 0..output.len() {
        budget.work(1)?;
        let value = output[index];
        let duplicate = if retained == 0 {
            false
        } else {
            budget.work(2)?;
            output[retained - 1] == value
        };
        if !duplicate {
            budget.work(1)?;
            output[retained] = value;
            retained += 1;
        }
    }
    output.truncate(retained);
    budget.poll()?;
    Ok(output)
}

pub(super) fn copy_expr_kind(budget: &dyn Budget, value: &ExprKind) -> CheckResult<ExprKind> {
    record(budget)?;
    Ok(match value {
        ExprKind::Missing(children) => ExprKind::Missing(if children.is_empty() {
            Vec::new()
        } else {
            sequence(budget, children, |child| Ok(*child))?
        }),
        ExprKind::Hole => ExprKind::Hole,
        ExprKind::Break => ExprKind::Break,
        ExprKind::Continue => ExprKind::Continue,
        ExprKind::Return(value) => ExprKind::Return(*value),
        ExprKind::Int(value) => ExprKind::Int(*value),
        ExprKind::Float(value) => ExprKind::Float(*value),
        ExprKind::Bool(value) => ExprKind::Bool(*value),
        ExprKind::Name(value) => ExprKind::Name(copy_text(budget, value)?),
        ExprKind::Str(parts) => ExprKind::Str(sequence(budget, parts, |part| {
            record(budget)?;
            Ok(match part {
                StrPart::Text(value) => StrPart::Text(copy_text(budget, value)?),
                StrPart::Hole {
                    expr,
                    source_text,
                    format,
                } => {
                    if format.is_some() {
                        record(budget)?;
                    }
                    StrPart::Hole {
                        expr: *expr,
                        source_text: copy_text(budget, source_text)?,
                        format: *format,
                    }
                }
            })
        })?),
        ExprKind::Field {
            base,
            name,
            optional,
        } => ExprKind::Field {
            base: *base,
            name: copy_name(budget, name)?,
            optional: *optional,
        },
        ExprKind::MethodCall {
            base,
            name,
            type_args,
            args,
            optional,
            access_span,
            open_paren_span,
        } => ExprKind::MethodCall {
            base: *base,
            name: copy_name(budget, name)?,
            type_args: sequence(budget, type_args, |value| Ok(*value))?,
            args: copy_args(budget, args)?,
            optional: *optional,
            access_span: *access_span,
            open_paren_span: *open_paren_span,
        },
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => ExprKind::Call {
            callee: *callee,
            type_args: sequence(budget, type_args, |value| Ok(*value))?,
            args: copy_args(budget, args)?,
        },
        ExprKind::Index { base, index } => ExprKind::Index {
            base: *base,
            index: *index,
        },
        ExprKind::Range {
            start,
            end,
            inclusive,
        } => ExprKind::Range {
            start: *start,
            end: *end,
            inclusive: *inclusive,
        },
        ExprKind::Unary { op, operand } => ExprKind::Unary {
            op: *op,
            operand: *operand,
        },
        ExprKind::Binary { op, lhs, rhs } => ExprKind::Binary {
            op: *op,
            lhs: *lhs,
            rhs: *rhs,
        },
        ExprKind::Chain { operands, ops } => ExprKind::Chain {
            operands: sequence(budget, operands, |value| Ok(*value))?,
            ops: sequence(budget, ops, |value| Ok(*value))?,
        },
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => ExprKind::If {
            condition: *condition,
            then_branch: *then_branch,
            else_branch: *else_branch,
        },
        ExprKind::Match {
            scrutinee,
            arms,
            source,
        } => ExprKind::Match {
            scrutinee: *scrutinee,
            arms: copy_arms(budget, arms)?,
            source: *source,
        },
        ExprKind::Block(block) => ExprKind::Block(ast::Block {
            statements: sequence(budget, &block.statements, |value| {
                copy_statement(budget, value)
            })?,
            tail: block.tail,
        }),
        ExprKind::Closure {
            params,
            return_type,
            body,
        } => ExprKind::Closure {
            params: sequence(budget, params, |value| {
                record(budget)?;
                Ok(ast::ClosureParam {
                    pattern: value.pattern,
                    ty: value.ty,
                })
            })?,
            return_type: *return_type,
            body: *body,
        },
        ExprKind::Try(value) => ExprKind::Try(*value),
        ExprKind::Spawn(value) => ExprKind::Spawn(*value),
        ExprKind::Scope {
            body,
            deterministic,
        } => ExprKind::Scope {
            body: *body,
            deterministic: *deterministic,
        },
        ExprKind::List(values) => ExprKind::List(sequence(budget, values, |value| Ok(*value))?),
        ExprKind::MapLit(values) => ExprKind::MapLit(sequence(budget, values, |value| Ok(*value))?),
        ExprKind::Tuple(values) => ExprKind::Tuple(sequence(budget, values, |value| Ok(*value))?),
    })
}

pub(super) fn copy_args(budget: &dyn Budget, values: &[ast::Arg]) -> CheckResult<Vec<ast::Arg>> {
    sequence(budget, values, |value| copy_arg(budget, value))
}

pub(super) fn copy_arg(budget: &dyn Budget, value: &ast::Arg) -> CheckResult<ast::Arg> {
    record(budget)?;
    Ok(ast::Arg {
        label: value
            .label
            .as_ref()
            .map(|name| copy_name(budget, name))
            .transpose()?,
        value: value.value,
        by_ref: value.by_ref,
        base: value.base,
    })
}

pub(super) fn copy_name(budget: &dyn Budget, value: &ast::Name) -> CheckResult<ast::Name> {
    record(budget)?;
    Ok(ast::Name {
        text: copy_text(budget, &value.text)?,
        span: value.span,
    })
}

pub(super) fn copy_arms(
    budget: &dyn Budget,
    values: &[ast::MatchArm],
) -> CheckResult<Vec<ast::MatchArm>> {
    sequence(budget, values, |value| {
        record(budget)?;
        Ok(ast::MatchArm {
            pat: value.pat,
            guard: value.guard,
            body: value.body,
        })
    })
}

pub(super) fn copy_statement(budget: &dyn Budget, value: &ast::Stmt) -> CheckResult<ast::Stmt> {
    record(budget)?;
    let kind = match &value.kind {
        ast::StmtKind::Let {
            mutable,
            target,
            ty,
            value,
        } => ast::StmtKind::Let {
            mutable: *mutable,
            target: *target,
            ty: *ty,
            value: *value,
        },
        ast::StmtKind::Assign { target, op, value } => ast::StmtKind::Assign {
            target: *target,
            op: *op,
            value: *value,
        },
        ast::StmtKind::Expr(expr) => ast::StmtKind::Expr(*expr),
        ast::StmtKind::RejectedFunction(function) => {
            ast::StmtKind::RejectedFunction(copy_rejected_function(budget, function)?)
        }
        ast::StmtKind::Loop(kind) => ast::StmtKind::Loop(match kind {
            ast::LoopKind::Iter {
                inout,
                pat,
                iterable,
                body,
            } => ast::LoopKind::Iter {
                inout: *inout,
                pat: *pat,
                iterable: *iterable,
                body: *body,
            },
            ast::LoopKind::While { condition, body } => ast::LoopKind::While {
                condition: *condition,
                body: *body,
            },
            ast::LoopKind::Infinite { body } => ast::LoopKind::Infinite { body: *body },
        }),
        ast::StmtKind::Assert { condition, message } => ast::StmtKind::Assert {
            condition: *condition,
            message: *message,
        },
    };
    Ok(ast::Stmt {
        kind,
        span: value.span,
    })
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
    let mut output = RetirementPermit::new(budget, 1)?.create(Vec::new);
    reserve_vec(budget, output.as_mut(), &mut 0, values.len())?;
    for value in values {
        budget.work(1)?;
        let value = copy(value)?;
        output.as_mut().push(value);
    }
    budget.poll()?;
    Ok(output.into_inner())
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

fn copy_rejected_function(
    budget: &dyn Budget,
    function: &ast::RejectedFunction,
) -> CheckResult<ast::RejectedFunction> {
    record(budget)?;
    Ok(ast::RejectedFunction {
        name: copy_name(budget, &function.name)?,
        generics: sequence(budget, &function.generics, |generic| {
            record(budget)?;
            Ok(ast::GenericParam {
                name: copy_name(budget, &generic.name)?,
                bounds: sequence(budget, &generic.bounds, |bound| Ok(*bound))?,
            })
        })?,
        params: sequence(budget, &function.params, |param| {
            record(budget)?;
            Ok(ast::Param {
                pattern: param.pattern,
                inout: param.inout,
                read: param.read,
                ty: param.ty,
                default: param.default,
            })
        })?,
        return_type: function.return_type,
        uses: function
            .uses
            .as_ref()
            .map(|uses| {
                record(budget)?;
                Ok::<_, CompilerError>(ast::UsesClause {
                    effects: sequence(budget, &uses.effects, |effect| {
                        record(budget)?;
                        Ok(ast::EffectPath {
                            segments: sequence(budget, &effect.segments, |name| {
                                copy_name(budget, name)
                            })?,
                            span: effect.span,
                        })
                    })?,
                    span: uses.span,
                })
            })
            .transpose()?,
        sig_end: function.sig_end,
        body: function.body,
        span: function.span,
    })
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
