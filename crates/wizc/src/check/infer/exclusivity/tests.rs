use super::*;
use crate::check::infer::tests::append_expr;
use crate::check::infer::{Checker, InferenceTxn, ProbeViability};
use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;

#[derive(Default)]
struct Fixture {
    ast: ast::Module,
    tables: ModuleTables,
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
        Exclusivity::new(&self.ast, &self.tables)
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
            "`{name}` is passed inout twice with overlapping paths — two inout paths must be statically disjoint fields"
        ),
    )
}

#[test]
fn path_overlap_requires_a_distinct_corresponding_field() {
    use Seg::{Field, Index};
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
        assert_eq!(disjoint(&left, &right), expected, "{left:?}, {right:?}");
        assert_eq!(disjoint(&right, &left), expected, "{right:?}, {left:?}");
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
    let path = fixture.owner().path(path_expr).unwrap();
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
    assert!(fixture.owner().path(path_expr).is_none());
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
    fixture.owner().accesses(indexed, &mut |root, name, segs| {
        accesses.push((root.slot, name.to_owned(), segs.to_vec()));
    });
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
        .accesses(unresolved, &mut |_, name, _| accesses.push(name.to_owned()));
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
    assert_eq!(
        fixture.owner().call(
            &[
                arg(alias, true),
                arg(third, true),
                arg(other, true),
                arg(reads, false),
                arg(alias, false)
            ],
            Some(receiver),
            span
        ),
        [
            overlap("receiver", span),
            overlap("receiver", span),
            overlap("alias", span),
            call_read("other", span),
            call_read("receiver", span),
            call_read("receiver", span)
        ]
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
    assert!(
        fixture
            .owner()
            .call(&[arg(self_index, true)], None, span)
            .is_empty()
    );
    assert_eq!(
        fixture
            .owner()
            .call(&[arg(xs, true), arg(foreign_index, true)], None, span),
        [call_read("xs", span)]
    );
}

#[test]
fn storage_identity_includes_body_and_slot_instead_of_source_spelling() {
    let mut fixture = Fixture::default();
    let first = fixture.name("same", 0, 0);
    let second = fixture.name("same", 1, 0);
    let third = fixture.name("same", 0, 1);
    let span = Span::new(50, 70);
    assert!(
        fixture
            .owner()
            .call(
                &[arg(first, true), arg(second, true), arg(third, false)],
                None,
                span
            )
            .is_empty()
    );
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
    let held = owner.path(held).unwrap();
    assert!(owner.iteration(allowed, &held).is_empty());
    assert_eq!(
        owner.iteration(body, &held),
        [Diagnostic::error(
            "exclusivity",
            fixture.ast.expr(body).span,
            "`record` is held for mutating iteration, so its collection cannot be accessed inside the loop body"
        )]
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
        let held = owner.path(projection).unwrap();
        assert_eq!(held.segs.len(), 20_000);
        assert_eq!(owner.iteration(body, &held).len(), 1);
        assert_eq!(owner.iteration(projection, &held).len(), 1);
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
    let mut fresh_tables = ModuleTables {
        storage_roots: fixture.tables.storage_roots.clone(),
        ..ModuleTables::default()
    };
    let make = |tables| {
        let mut checker = Checker::new(
            &world,
            ModuleId(0),
            &fixture.ast,
            &[],
            tables,
            vec![],
            vec![],
        );
        checker.push_body(body, Ty::unit(), false);
        checker
    };
    let mut checker = make(&mut fixture.tables);
    let mut fresh = make(&mut fresh_tables);
    let args = [arg(name, true), arg(name, false)];
    let span = Span::new(50, 70);
    let held = Exclusivity::new(&fixture.ast, &checker.tables)
        .path(name)
        .unwrap();
    let check = |checker: &mut Checker<'_>| {
        checker.check_exclusivity(&args, None, span);
        checker.check_iteration_access(name, &held);
    };
    let outcome = checker.probe_call(check);
    assert!(matches!(outcome.viability, ProbeViability::Invalid));
    checker.assert_same(&fresh);
    {
        let mut outer = InferenceTxn::new(&mut checker, true);
        check(&mut outer);
        let mut inner = InferenceTxn::new(&mut outer, true);
        check(&mut inner);
        inner.commit();
    }
    checker.assert_same(&fresh);
    check(&mut checker);
    check(&mut fresh);
    checker.pop_body();
    fresh.pop_body();
    checker.finish();
    fresh.finish();
    assert_eq!(fixture.tables, fresh_tables);
    assert_eq!(fixture.tables.diagnostics.len(), 2);
    assert_eq!(fixture.tables.diagnostics[0], call_read("held", span));
}
