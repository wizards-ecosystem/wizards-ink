use crate::ast::ExprKind;
use crate::check::IndexKind;
use crate::check::infer::obligations::UNKNOWN_HERE;
use crate::check::infer::{CheckResult, Checker, materialize};
use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::check::world::Domains;
use wizir::ids::ExprId;
use wizir::span::Span;

use super::Walk;

const MAP_COMPOUND: &str =
    "map entries update with `m[k] = ...`: a compound read could find nothing";
const INVALID_ASSIGN_TARGET: &str =
    "only a variable, a field path, an index, or a tuple of those can be assigned";

impl<'input> Walk<'input> {
    pub(super) fn place(&mut self, expr: ExprId, need_mut: bool) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(expr).span;
            match materialize::copy_expr_kind(checker.budget, &checker.ast.expr(expr).kind)? {
                ExprKind::Name(name) => {
                    walk.result(checker.place_name(expr, &name, need_mut, span)?)?;
                }
                ExprKind::Field {
                    base,
                    name,
                    optional,
                } => {
                    if optional {
                        checker.error("optional-place", span, "`?.` paths cannot be mutated")?;
                    }
                    walk.next(move |checker, walk| {
                        let base_ty = walk.take()?;
                        checker.push_expr_ty(base, checker.copy_ty(&base_ty)?)?;
                        let ty = checker.place_field(expr, &base_ty, &name, span)?;
                        walk.result(ty)
                    })?;
                    walk.place(base, need_mut)?;
                }
                ExprKind::Index { base, index } => {
                    walk.next(move |checker, walk| {
                        walk.take()?;
                        let base_ty = checker.place_type_only(base)?;
                        checker.push_expr_ty(base, checker.copy_ty(&base_ty)?)?;
                        walk.next(move |checker, walk| {
                            let ty = walk.take()?;
                            checker.push_audit(span, checker.copy_ty(&ty)?)?;
                            walk.result(ty)
                        })?;
                        walk.index(checker, expr, &base_ty, index, true, span)
                    })?;
                    walk.place(base, need_mut)?;
                }
                ExprKind::Missing(_) => walk.infer(expr, None)?,
                _ => {
                    checker.error(
                        "invalid-place",
                        span,
                        "expected a variable, field path, or index",
                    )?;
                    walk.result(materialize::error_type(checker.budget)?)?;
                }
            }
            Ok(())
        })
    }

    /// The place an `&` argument lends, its type written down as an assigned place's is.
    pub(super) fn lent_place(&mut self, expr: ExprId) -> CheckResult<()> {
        self.recorded(expr)?;
        self.place(expr, true)
    }

    fn recorded(&mut self, expr: ExprId) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let ty = walk.take()?;
            checker.push_expr_ty(expr, checker.copy_ty(&ty)?)?;
            walk.result(ty)
        })
    }

    pub(super) fn assignment_target(&mut self, target: ExprId, compound: bool) -> CheckResult<()> {
        self.next(move |checker, walk| {
            let span = checker.ast.expr(target).span;
            walk.recorded(target)?;
            match materialize::copy_expr_kind(checker.budget, &checker.ast.expr(target).kind)? {
                ExprKind::Name(_) => walk.place(target, true)?,
                ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    walk.next(move |checker, _| {
                        if compound
                            && matches!(checker.ast.expr(target).kind, ExprKind::Index { .. })
                            && checker.tables.index_kind.get(&target) == Some(&IndexKind::MapKey)
                        {
                            checker.error("map-compound", span, MAP_COMPOUND)?;
                        }
                        Ok(())
                    })?;
                    walk.place(target, true)?;
                }
                ExprKind::Tuple(items) => {
                    if compound {
                        checker.error(
                            "tuple-compound",
                            span,
                            "compound assignment needs a single target",
                        )?;
                    }
                    let start = walk.values.len();
                    walk.next(move |checker, walk| {
                        let items = walk.take_many(start)?;
                        walk.result(checker.tuple_type(items)?)?;
                        Ok(())
                    })?;
                    for element in items.into_iter().rev() {
                        walk.assignment_target(element, false)?;
                    }
                }
                ExprKind::Missing(_) => walk.infer(target, None)?,
                _ => {
                    checker.error("invalid-assign-target", span, INVALID_ASSIGN_TARGET)?;
                    walk.result(materialize::error_type(checker.budget)?)?;
                }
            }
            Ok(())
        })
    }

    pub(super) fn index(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        base_ty: &Ty,
        index: ExprId,
        write: bool,
        span: Span,
    ) -> CheckResult<()> {
        let open = checker.hole_open(base_ty)?;
        let mut container = checker.shallow(base_ty)?;
        match &mut container {
            Ty::List(_) | Ty::Bytes => {
                self.next(move |checker, walk| {
                    walk.sequence_index(checker, expr, container, index)
                })?;
                self.infer(index, None)?;
            }
            Ty::Map(key, value) => {
                let key = key.take();
                let value = value.take();
                self.next(move |checker, walk| {
                    walk.take()?;
                    checker.insert_index_kind(expr, IndexKind::MapKey)?;
                    walk.result(if write {
                        value
                    } else {
                        checker.option_of(value)?
                    })
                })?;
                self.infer(index, Some(key))?;
            }
            Ty::Str => {
                self.next(move |checker, walk| walk.string_index(checker, write, span))?;
                self.infer(index, None)?;
            }
            Ty::Struct(id, args)
                if let Some(domains) = checker.world.domains
                    && (*id == domains.arena || *id == domains.graph) =>
            {
                let graph = *id == domains.graph;
                let args = std::mem::take(args);
                self.next(move |checker, walk| {
                    walk.domain_index(checker, expr, domains, graph, args, index)
                })?;
                self.infer(index, None)?;
            }
            Ty::Never => self.unindexed(index, materialize::never_type(checker.budget)?)?,
            Ty::Error => self.unindexed(index, materialize::error_type(checker.budget)?)?,
            Ty::Var(_) if open => {
                self.unindexed(index, checker.unreached(base_ty, span, UNKNOWN_HERE)?)?;
            }
            Ty::Var(_) => {
                checker.error("cannot-infer", span, UNKNOWN_HERE)?;
                self.unindexed(index, materialize::error_type(checker.budget)?)?;
            }
            other => {
                let shown = checker.show(other)?;
                shown.retire_in(checker.budget, |shown| {
                    checker.error("bad-index", span, format_args!("{shown} is not indexable"))
                })?;
                self.unindexed(index, materialize::error_type(checker.budget)?)?;
            }
        }
        Ok(())
    }

    fn sequence_index(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        mut container: Ty,
        index: ExprId,
    ) -> CheckResult<()> {
        let ty = self.take()?;
        let budget = checker.budget;
        let mut is_range = false;
        let result = (|| {
            let shallow = checker.shallow(&ty)?;
            is_range = matches!(&shallow, Ty::Struct(id, _) if *id == checker.world.range);
            retire::finish(budget, shallow, Ok(()))
        })();
        if let Err(error) = result {
            return retire::finish(budget, ty, Err(error));
        }
        if is_range {
            retire::finish(budget, ty, Ok(()))?;
            checker.insert_index_kind(expr, IndexKind::ListSlice)?;
            return self.result(container);
        }
        let what = match container {
            Ty::Bytes => "a byte index",
            _ => "a list index",
        };
        checker.consume_as(
            ty,
            materialize::int_type,
            checker.ast.expr(index).span,
            what,
        )?;
        checker.insert_index_kind(expr, IndexKind::ListIndex)?;
        let element = match &mut container {
            Ty::List(element) => element.take(),
            _ => materialize::integer_type(budget, wizir::numeric::IntKind::U8)?,
        };
        self.result(element)
    }

    fn domain_index(
        &mut self,
        checker: &mut Checker<'input>,
        expr: ExprId,
        domains: Domains,
        graph: bool,
        mut args: Vec<Ty>,
        index: ExprId,
    ) -> CheckResult<()> {
        let found = self.take()?;
        let budget = checker.budget;
        let link =
            graph && matches!(checker.shallow(&found)?, Ty::Struct(id, _) if id == domains.link);
        let (kind, wanted, element) = if link {
            let wanted = materialize::struct_type(budget, domains.link, checker.copy_tys(&args)?)?;
            (IndexKind::Link, wanted, args[1].take())
        } else {
            let handle =
                materialize::struct_type(budget, domains.handle, checker.copy_tys(&args[..1])?)?;
            let kind = if graph {
                IndexKind::Node
            } else {
                IndexKind::Slot
            };
            (kind, handle, args[0].take())
        };
        let span = checker.ast.expr(index).span;
        let result = checker.unify_at(&found, &wanted, span, "a handle into this domain");
        let result = retire::finish(budget, wanted, result);
        let result = retire::finish(budget, args, result);
        retire::finish(budget, found, result)?;
        checker.insert_index_kind(expr, kind)?;
        self.result(element)
    }

    fn string_index(
        &mut self,
        checker: &mut Checker<'input>,
        write: bool,
        span: Span,
    ) -> CheckResult<()> {
        let ty = self.take()?;
        let is_range =
            matches!(checker.shallow(&ty)?, Ty::Struct(id, _) if id == checker.world.range);
        if write {
            checker.error(
                "no-string-position-write",
                span,
                "String positions are not assignable: named slices return values; build a replacement String and assign the whole variable",
            )?;
        } else if is_range {
            checker.error(
                "no-string-slice",
                span,
                "a bracket does not say whether its unit is code points or bytes: use `text.slice(range)` or `text.byte_slice(range)`",
            )?;
        } else {
            checker.error(
                "no-string-index",
                span,
                "strings aren't bracket-indexable: iterate `chars()` or use `s.slice(range)` / `s.byte_slice(range)`",
            )?;
        }
        self.result(materialize::error_type(checker.budget)?)
    }

    fn unindexed(&mut self, index: ExprId, ty: Ty) -> CheckResult<()> {
        self.result(ty)?;
        self.discard()?;
        self.argument(index, None, false)
    }
}
