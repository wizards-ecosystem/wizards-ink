use crate::ast::{self, ExprKind, StrPart};
use crate::check::infer::CheckResult;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::copy_text;

use super::{record, sequence};

#[expect(clippy::too_many_lines, reason = "one match over the closed ExprKind")]
pub(in crate::check::infer) fn copy_expr_kind(
    budget: &dyn Budget,
    value: &ExprKind,
) -> CheckResult<ExprKind> {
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
        ExprKind::Str(parts) => {
            ExprKind::Str(sequence(budget, parts, |part| copy_str_part(budget, part))?)
        }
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
                    pat: value.pat,
                    ty: value.ty,
                })
            })?,
            return_type: *return_type,
            body: *body,
        },
        ExprKind::Try(value) => ExprKind::Try(*value),
        ExprKind::Spawn(value) => ExprKind::Spawn(*value),
        ExprKind::Supervise { policy, thunk } => ExprKind::Supervise {
            policy: *policy,
            thunk: *thunk,
        },
        ExprKind::Scope { body } => ExprKind::Scope { body: *body },
        ExprKind::List(values) => ExprKind::List(sequence(budget, values, |value| Ok(*value))?),
        ExprKind::MapLit(values) => ExprKind::MapLit(sequence(budget, values, |value| Ok(*value))?),
        ExprKind::Tuple(values) => ExprKind::Tuple(sequence(budget, values, |value| Ok(*value))?),
    })
}

pub(in crate::check::infer) fn copy_args(
    budget: &dyn Budget,
    values: &[ast::Arg],
) -> CheckResult<Vec<ast::Arg>> {
    sequence(budget, values, |value| copy_arg(budget, value))
}

pub(in crate::check::infer) fn copy_arg(
    budget: &dyn Budget,
    value: &ast::Arg,
) -> CheckResult<ast::Arg> {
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

pub(in crate::check::infer) fn copy_name(
    budget: &dyn Budget,
    value: &ast::Name,
) -> CheckResult<ast::Name> {
    record(budget)?;
    Ok(ast::Name {
        text: copy_text(budget, &value.text)?,
        span: value.span,
    })
}

pub(in crate::check::infer) fn copy_arms(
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

pub(in crate::check::infer) fn copy_statement(
    budget: &dyn Budget,
    value: &ast::Stmt,
) -> CheckResult<ast::Stmt> {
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
                pat,
                iterable,
                body,
            } => ast::LoopKind::Iter {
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

fn copy_str_part(budget: &dyn Budget, part: &StrPart) -> CheckResult<StrPart> {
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
                resource: generic.resource,
                bounds: sequence(budget, &generic.bounds, |bound| Ok(*bound))?,
            })
        })?,
        params: sequence(budget, &function.params, |param| {
            record(budget)?;
            Ok(ast::Param {
                pat: param.pat,
                inout: param.inout,
                read: param.read,
                transfer: param.transfer,
                ty: param.ty,
                default: param.default,
            })
        })?,
        return_type: function.return_type,
        uses: function
            .uses
            .as_ref()
            .map(|uses| copy_uses_clause(budget, uses))
            .transpose()?,
        signature_end: function.signature_end,
        body: function.body,
        span: function.span,
    })
}

fn copy_uses_clause(budget: &dyn Budget, uses: &ast::UsesClause) -> CheckResult<ast::UsesClause> {
    record(budget)?;
    Ok(ast::UsesClause {
        effects: sequence(budget, &uses.effects, |effect| {
            record(budget)?;
            Ok(ast::EffectPath {
                segments: sequence(budget, &effect.segments, |name| copy_name(budget, name))?,
                span: effect.span,
            })
        })?,
        span: uses.span,
    })
}
