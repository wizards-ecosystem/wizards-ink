use super::*;
use crate::check::infer::TableStorage;
use crate::check::infer::tests::append_expr;
use crate::check::infer::{Checker, InferenceTxn, ProbeViability};
use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
};

struct Fixture {
    ast: ast::Module,
    tables: ModuleTables,
    budget: CompilerControl,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            ast: ast::Module::default(),
            tables: ModuleTables::default(),
            budget: CompilerControl::new(CompilerProfile::default()),
        }
    }
}

impl Fixture {
    fn name(&mut self, name: &str, body: u32, slot: u32) -> ExprId {
        let expr = append_expr(&mut self.ast, ExprKind::Name(name.to_owned()));
        self.tables.storage_roots.insert(
            expr,
            StorageRoot {
                body: ExprId(body),
                slot,
            },
        );
        expr
    }

    fn field(&mut self, base: ExprId, name: &str) -> ExprId {
        append_expr(
            &mut self.ast,
            ExprKind::Field {
                base,
                name: ast::Name {
                    text: name.to_owned(),
                    span: Span::new(0, 1),
                },
                optional: false,
            },
        )
    }

    fn index(&mut self, base: ExprId, index: ExprId) -> ExprId {
        append_expr(&mut self.ast, ExprKind::Index { base, index })
    }

    fn owner(&self) -> Exclusivity<'_> {
        Exclusivity::new(&self.budget, &self.ast, &self.tables)
    }
}

fn arg(value: ExprId, is_ref: bool) -> ast::Arg {
    ast::Arg {
        label: None,
        value,
        is_ref,
    }
}

fn call_read(name: &str, span: Span) -> Diagnostic {
    Diagnostic::error(
        "exclusivity",
        span,
        format!("`{name}` is passed inout in this call, so it cannot also be read here"),
    )
}

fn overlap(name: &str, span: Span) -> Diagnostic {
    Diagnostic::error(
        "exclusivity",
        span,
        format!(
            "`{name}` is passed inout twice with overlapping paths: two inout paths must be statically disjoint fields"
        ),
    )
}

fn assert_diagnostics(
    budget: &dyn Budget,
    actual: Transferred<Vec<Diagnostic>>,
    expected: &[Diagnostic],
) {
    assert_eq!(actual.as_ref(), expected);
    actual.retire_in(budget).unwrap();
}

#[test]
fn path_overlap_requires_a_distinct_corresponding_field() {
    use Seg::{Field, Index};
    let budget = CompilerControl::new(CompilerProfile::default());
    let field = || Field("left".to_owned());
    let other = || Field("right".to_owned());
    for (left, right, expected) in [
        (vec![], vec![], false),
        (vec![], vec![field()], false),
        (vec![field()], vec![field(), other()], false),
        (vec![field()], vec![other()], true),
        (vec![Index], vec![Index], false),
        (vec![Index], vec![field()], false),
        (vec![field(), Index], vec![field(), Index], false),
        (vec![Index, field()], vec![Index, other()], true),
        (
            vec![field(), Index, field()],
            vec![field(), Index, other()],
            true,
        ),
    ] {
        assert_eq!(
            disjoint(&budget, &left, &right).unwrap(),
            expected,
            "{left:?}, {right:?}"
        );
        assert_eq!(
            disjoint(&budget, &right, &left).unwrap(),
            expected,
            "{right:?}, {left:?}"
        );
    }
}

#[test]
fn paths_resolve_storage_at_the_base_name_and_keep_projection_order() {
    let mut fixture = Fixture::default();
    let root = fixture.name("record", 11, 4);
    let index = fixture.name("offset", 11, 5);
    let field = fixture.field(root, "rows");
    let indexed = fixture.index(field, index);
    let path_expr = fixture.field(indexed, "value");
    fixture.tables.storage_roots.insert(
        path_expr,
        StorageRoot {
            body: ExprId(99),
            slot: 0,
        },
    );
    let path = fixture.owner().path(path_expr).unwrap().unwrap();
    assert_eq!(path.storage, fixture.tables.storage_roots[&root]);
    assert_eq!(path.name, "record");
    assert_eq!(
        path.segs,
        [
            Seg::Field("rows".to_owned()),
            Seg::Index,
            Seg::Field("value".to_owned())
        ]
    );
    fixture.tables.storage_roots.remove(&root);
    assert!(fixture.owner().path(path_expr).unwrap().is_none());
}

#[test]
fn access_order_is_maximal_path_then_indices_from_the_base_outward() {
    let mut fixture = Fixture::default();
    let root = fixture.name("rows", 0, 0);
    let inner = fixture.name("inner", 0, 1);
    let outer = fixture.name("outer", 0, 2);
    let indexed = fixture.index(root, inner);
    let field = fixture.field(indexed, "cells");
    let indexed = fixture.index(field, outer);
    let mut accesses = Vec::new();
    fixture
        .owner()
        .accesses(indexed, &mut |root, name, segs| {
            accesses.push((root.slot, name.to_owned(), segs.to_vec()));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        accesses,
        [
            (
                0,
                "rows".to_owned(),
                vec![Seg::Index, Seg::Field("cells".to_owned()), Seg::Index]
            ),
            (1, "inner".to_owned(), vec![]),
            (2, "outer".to_owned(), vec![])
        ]
    );
    let base = append_expr(&mut fixture.ast, ExprKind::Tuple(vec![outer, inner]));
    let unresolved = fixture.index(base, root);
    let mut accesses = Vec::new();
    fixture
        .owner()
        .accesses(unresolved, &mut |_, name, _| {
            accesses.push(name.to_owned());
            Ok(())
        })
        .unwrap();
    assert_eq!(accesses, ["outer", "inner", "rows"]);
}

#[test]
fn calls_preserve_pair_order_read_order_and_per_expression_storage_deduplication() {
    let mut fixture = Fixture::default();
    let receiver = fixture.name("receiver", 0, 0);
    let alias = fixture.name("alias", 0, 0);
    let third = fixture.name("third", 0, 0);
    let other = fixture.name("other", 0, 1);
    let reads = append_expr(
        &mut fixture.ast,
        ExprKind::Tuple(vec![other, alias, other, third]),
    );
    let span = Span::new(50, 70);
    let diagnostics = fixture
        .owner()
        .call(
            &[
                arg(alias, true),
                arg(third, true),
                arg(other, true),
                arg(reads, false),
                arg(alias, false),
            ],
            Some(receiver),
            span,
        )
        .unwrap();
    assert_diagnostics(
        &fixture.budget,
        diagnostics,
        &[
            overlap("receiver", span),
            overlap("receiver", span),
            overlap("alias", span),
            call_read("other", span),
            call_read("receiver", span),
            call_read("receiver", span),
        ],
    );
}

#[test]
fn own_path_exemption_does_not_exempt_another_arguments_index_read() {
    let mut fixture = Fixture::default();
    let xs = fixture.name("xs", 0, 0);
    let ys = fixture.name("ys", 0, 1);
    let self_index = fixture.index(xs, xs);
    let foreign_index = fixture.index(ys, xs);
    let span = Span::new(50, 70);
    let diagnostics = fixture
        .owner()
        .call(&[arg(self_index, true)], None, span)
        .unwrap();
    assert_diagnostics(&fixture.budget, diagnostics, &[]);
    let diagnostics = fixture
        .owner()
        .call(&[arg(xs, true), arg(foreign_index, true)], None, span)
        .unwrap();
    assert_diagnostics(&fixture.budget, diagnostics, &[call_read("xs", span)]);
}

#[test]
fn storage_identity_includes_body_and_slot_instead_of_source_spelling() {
    let mut fixture = Fixture::default();
    let first = fixture.name("same", 0, 0);
    let second = fixture.name("same", 1, 0);
    let third = fixture.name("same", 0, 1);
    let span = Span::new(50, 70);
    let diagnostics = fixture
        .owner()
        .call(
            &[arg(first, true), arg(second, true), arg(third, false)],
            None,
            span,
        )
        .unwrap();
    assert_diagnostics(&fixture.budget, diagnostics, &[]);
}

#[test]
fn iteration_preserves_disjoint_siblings_and_reports_held_name_at_body_span() {
    let mut fixture = Fixture::default();
    let root = fixture.name("record", 0, 0);
    let alias = fixture.name("captured", 0, 0);
    let shadow = fixture.name("record", 1, 0);
    let held = fixture.field(root, "rows");
    let sibling = fixture.field(alias, "count");
    let allowed = append_expr(&mut fixture.ast, ExprKind::Tuple(vec![sibling, shadow]));
    let body = append_expr(
        &mut fixture.ast,
        ExprKind::Tuple(vec![allowed, alias, root]),
    );
    let owner = fixture.owner();
    let held = owner.path(held).unwrap().unwrap();
    let diagnostics = owner.iteration(allowed, &held).unwrap();
    assert_diagnostics(&fixture.budget, diagnostics, &[]);
    let diagnostics = owner.iteration(body, &held).unwrap();
    assert_diagnostics(
        &fixture.budget,
        diagnostics,
        &[Diagnostic::error(
            "exclusivity",
            fixture.ast.expr(body).span,
            "`record` is held for mutating iteration, so its collection cannot be accessed inside the loop body",
        )],
    );
}

#[test]
fn deep_access_and_projection_paths_use_an_ordinary_thread() {
    std::thread::spawn(|| {
        let mut fixture = Fixture::default();
        let root = fixture.name("outer", 0, 0);
        let mut body = root;
        let mut projection = root;
        for _ in 0..20_000 {
            body = append_expr(
                &mut fixture.ast,
                ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(body),
                }),
            );
            projection = fixture.field(projection, "next");
        }
        let owner = fixture.owner();
        let held = owner.path(projection).unwrap().unwrap();
        assert_eq!(held.segs.len(), 20_000);
        assert_eq!(owner.iteration(body, &held).unwrap().as_ref().len(), 1);
        assert_eq!(
            owner.iteration(projection, &held).unwrap().as_ref().len(),
            1
        );
    })
    .join()
    .unwrap();
}

#[test]
fn exclusivity_diagnostics_rollback_with_candidates_and_nested_transactions() {
    let world = World::new();
    let mut fixture = Fixture::default();
    let name = fixture.name("held", 0, 0);
    let body = append_expr(&mut fixture.ast, ExprKind::Tuple(Vec::new()));
    let fresh_tables = ModuleTables {
        storage_roots: fixture.tables.storage_roots.clone(),
        ..ModuleTables::default()
    };
    let storage = TableStorage::default();
    let fresh_storage = TableStorage::default();
    let budget = CompilerControl::new(CompilerProfile::default());
    let fresh_budget = CompilerControl::new(CompilerProfile::default());
    let mut checker = Checker::new(
        &budget,
        &world,
        ModuleId(0),
        &fixture.ast,
        &[],
        std::mem::take(&mut fixture.tables),
        &storage,
        vec![],
        vec![],
    )
    .unwrap();
    let mut fresh = Checker::new(
        &fresh_budget,
        &world,
        ModuleId(0),
        &fixture.ast,
        &[],
        fresh_tables,
        &fresh_storage,
        vec![],
        vec![],
    )
    .unwrap();
    checker.push_body(body, Ty::unit(), false).unwrap();
    fresh.push_body(body, Ty::unit(), false).unwrap();
    let args = [arg(name, true), arg(name, false)];
    let span = Span::new(50, 70);
    let held = Exclusivity::new(&budget, &fixture.ast, &checker.tables)
        .path(name)
        .unwrap()
        .unwrap();
    let check = |checker: &mut Checker<'_>| {
        checker.check_exclusivity(&args, None, span)?;
        checker.check_iteration_access(name, &held)
    };
    let outcome = checker.probe_call(check).unwrap();
    assert!(matches!(outcome.viability, ProbeViability::Invalid));
    checker.assert_same(&fresh);
    {
        let mut outer = InferenceTxn::new(&mut checker, true).unwrap();
        check(&mut outer).unwrap();
        let mut inner = InferenceTxn::new(&mut outer, true).unwrap();
        check(&mut inner).unwrap();
        inner.commit().unwrap();
    }
    checker.assert_same(&fresh);
    check(&mut checker).unwrap();
    check(&mut fresh).unwrap();
    checker.pop_body().unwrap();
    fresh.pop_body().unwrap();
    let tables = checker.finish().unwrap();
    let fresh_tables = fresh.finish().unwrap();
    assert_eq!(tables, fresh_tables);
    assert_eq!(tables.diagnostics.len(), 2);
    assert_eq!(tables.diagnostics[0], call_read("held", span));
}

fn limited(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn controlled_paths_prepare_complete_records_at_exact_boundaries() {
    let mut fixture = Fixture::default();
    let root = fixture.name("x", 0, 0);
    let projected = fixture.field(root, "f");
    for (expr, work, storage) in [(root, 7, 68), (projected, 11, 168)] {
        for (work_limit, storage_limit) in [
            (work, storage),
            (work + 1, storage + 1),
            (work - 1, storage),
            (work, storage - 1),
        ] {
            let budget = limited(work_limit, storage_limit);
            let owner = Exclusivity::new(&budget, &fixture.ast, &fixture.tables);
            let result = owner.path(expr);
            if work_limit >= work && storage_limit >= storage {
                let path = result.unwrap().unwrap();
                assert_eq!(path.storage, fixture.tables.storage_roots[&root]);
                assert_eq!(path.name, "x");
                assert_eq!(path.segs.len(), usize::from(expr == projected));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(fixture.tables.storage_roots.len(), 1);
            assert_eq!(fixture.ast.exprs.len(), 2);
        }
    }
}

#[test]
fn a_stopped_field_comparison_is_not_an_overlap_answer() {
    let left = [Seg::Field("x".to_owned())];
    let right = [Seg::Field("y".to_owned())];
    for work in [4, 5] {
        let budget = limited(work, 0);
        assert_eq!(disjoint(&budget, &left, &right), Ok(true));
        assert_eq!(budget.usage().work, 4);
    }
    let budget = limited(3, 0);
    assert!(matches!(
        disjoint(&budget, &left, &right),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let budget = limited(4, 0);
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        disjoint(&budget, &left, &right),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn a_cancelled_access_callback_prevents_later_accesses() {
    let mut fixture = Fixture::default();
    let first = fixture.name("first", 0, 0);
    let second = fixture.name("second", 0, 1);
    let expr = append_expr(&mut fixture.ast, ExprKind::Tuple(vec![first, second]));
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut visited = Vec::new();
    let owner = Exclusivity::new(&budget, &fixture.ast, &fixture.tables);
    assert_eq!(
        owner.accesses(expr, &mut |_, name, _| {
            visited.push(name.to_owned());
            assert!(budget.cancel_handle().cancel());
            budget.poll()
        }),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(visited, ["first"]);
    assert_eq!(budget.poll(), Err(CompilerError::Cancelled));
}

#[test]
fn child_enumeration_meters_parts_that_have_no_expression() {
    let mut fixture = Fixture::default();
    let expr = append_expr(
        &mut fixture.ast,
        ExprKind::Str(vec![
            ast::StrPart::Text("a".into()),
            ast::StrPart::Text("b".into()),
        ]),
    );
    for work in [3, 4] {
        let budget = limited(work, 0);
        assert!(
            fixture
                .ast
                .expression_children_in(&budget, expr)
                .unwrap()
                .is_empty()
        );
        assert_eq!(budget.usage().work, 3);
    }
    let budget = limited(2, 0);
    assert!(matches!(
        fixture.ast.expression_children_in(&budget, expr),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}
