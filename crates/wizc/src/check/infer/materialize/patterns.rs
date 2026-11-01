use crate::ast;
use crate::check::infer::CheckResult;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::copy_text;

use super::{copy_name, record, sequence};

pub(in crate::check::infer) fn copy_pat_kind(
    budget: &dyn Budget,
    value: &ast::PatKind,
) -> CheckResult<ast::PatKind> {
    record(budget)?;
    Ok(match value {
        ast::PatKind::Missing(children) => {
            ast::PatKind::Missing(sequence(budget, children, |child| Ok(*child))?)
        }
        ast::PatKind::Wildcard(parts) => {
            ast::PatKind::Wildcard(sequence(budget, parts, |id| Ok(*id))?)
        }
        ast::PatKind::Tuple(parts) => ast::PatKind::Tuple(sequence(budget, parts, |id| Ok(*id))?),
        ast::PatKind::Or(parts) => ast::PatKind::Or(sequence(budget, parts, |id| Ok(*id))?),
        ast::PatKind::Path { segments, args } => ast::PatKind::Path {
            segments: sequence(budget, segments, |name| copy_name(budget, name))?,
            args: args
                .as_ref()
                .map(|args| copy_pat_args(budget, args))
                .transpose()?,
        },
        ast::PatKind::LitInt(value) => ast::PatKind::LitInt(*value),
        ast::PatKind::LitBool(value) => ast::PatKind::LitBool(*value),
        ast::PatKind::LitStr(value) => ast::PatKind::LitStr(copy_text(budget, value)?),
        ast::PatKind::Range { lo, hi, inclusive } => ast::PatKind::Range {
            lo: *lo,
            hi: *hi,
            inclusive: *inclusive,
        },
    })
}

pub(in crate::check::infer) fn copy_pat_args(
    budget: &dyn Budget,
    value: &ast::PatArgs,
) -> CheckResult<ast::PatArgs> {
    record(budget)?;
    Ok(ast::PatArgs {
        args: sequence(budget, &value.args, |arg| {
            record(budget)?;
            Ok(ast::PatArg {
                label: arg
                    .label
                    .as_ref()
                    .map(|name| copy_name(budget, name))
                    .transpose()?,
                pat: arg.pat,
            })
        })?,
        rest: value.rest,
    })
}
