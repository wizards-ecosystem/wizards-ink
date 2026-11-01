use super::*;

use crate::check::infer::tests::with_pair;

#[test]
fn a_marked_declaration_shadows_a_cached_capture_without_becoming_a_local() {
    with_pair(|checker, _| {
        checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
        checker.lookup_local("outer").unwrap().unwrap();
        let name = ast::Name {
            text: "outer".into(),
            span: Span::new(10, 15),
        };
        checker
            .bind_rejected_name(&name, Span::new(10, 25))
            .unwrap();
        let Some(Resolved::MarkedLocal(mark, Ty::Error)) =
            checker.resolve_marked_local("outer").unwrap()
        else {
            panic!("the nearer rejected declaration must own the name")
        };
        assert_eq!(mark.declaration, name.span);
        assert!(checker.lookup_local("outer").unwrap().is_none());
        assert_eq!(checker.body().captures.len(), 1);
        assert!(checker.body().locals.is_empty());
    });
}

#[test]
fn a_recovery_body_does_not_capture_or_publish_an_outer_local() {
    with_pair(|checker, _| {
        checker.unify(&Ty::Var(0), &Ty::Int).unwrap().unwrap();
        checker
            .push_body_mode(ExprId(0), Ty::unit(), false, Some(Span::new(10, 25)))
            .unwrap();
        let Some(Resolved::MarkedLocal(mark, Ty::Int)) =
            checker.resolve_marked_local("outer").unwrap()
        else {
            panic!("a recovery read retains only the known type and source provenance")
        };
        checker.insert_marked_name(ExprId(0), mark).unwrap();
        checker.pop_body().unwrap();
        assert!(!checker.body().locals[0].used);
        assert!(checker.tables.name_resolutions.is_empty());
        assert!(checker.tables.bodies.is_empty());
        assert!(checker.tables.closures.is_empty());
        assert_eq!(
            checker.tables.marked_names[&ExprId(0)].declaration,
            Span::new(1, 6)
        );
    });
}
