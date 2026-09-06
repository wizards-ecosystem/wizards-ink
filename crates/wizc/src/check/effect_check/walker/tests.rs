use super::*;
use crate::ast::ExprKind;
use crate::check::types::BuiltinId;
use crate::compiler_control::{CompilerControl, CompilerLimits};

#[test]
fn silent_and_reporting_walks_preserve_erasure_and_unknown_semantics() {
    let world = World::new();
    let print = BuiltinId(
        world
            .builtins
            .iter()
            .position(|b| b.kind == world::Builtin::Print)
            .unwrap() as u32,
    );
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ExprKind::Name("print".into()),
        span: Span::new(0, 5),
    });
    module.exprs.push(ast::Expr {
        kind: ExprKind::Hole,
        span: Span::new(6, 7),
    });
    let mut tables = ModuleTables::default();
    tables.name_res.insert(ExprId(0), NameRes::Builtin(print));
    let analysis = EffectAnalysis::default();
    let mut outcomes = Vec::new();
    for report in [false, true] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics: u64::from(report),
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut walker = Walker::new(
            &budget,
            report,
            &world,
            &module,
            &analysis,
            &tables,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        walker.enter_test().unwrap();
        walker.expr(ExprId(0), Position::Value).unwrap();
        walker.expr(ExprId(1), Position::Value).unwrap();
        let outcome = walker.finish().unwrap();
        assert!(outcome.erased);
        assert!(outcome.effects.unknown);
        assert!(outcome.effects.ground.is_empty());
        assert!(outcome.calls.is_empty());
        assert_eq!(outcome.diagnostics.len(), usize::from(report));
        assert_eq!(budget.usage().diagnostics, u64::from(report));
        if report {
            assert_eq!(outcome.diagnostics[0].code, "escaping-effectful-fn");
        }
        outcomes.push(outcome);
    }
    assert_eq!(outcomes[0].effects, outcomes[1].effects);
}

#[test]
fn capture_chains_borrow_original_frames_and_stop_without_consuming_them() {
    let budget = CompilerControl::new(Default::default());
    let world = World::new();
    let module = ast::Module::default();
    let tables = ModuleTables::default();
    let analysis = EffectAnalysis::default();
    let locals = [CaptureSource::Local(7)];
    let captures = [CaptureSource::Capture(0)];
    let mut walker = Walker::new(
        &budget,
        false,
        &world,
        &module,
        &analysis,
        &tables,
        SlotEffects::new_in(&budget).unwrap(),
    )
    .unwrap();
    walker.enter_test().unwrap();
    walker.push_scope(Some(ExprId(1)), &locals, None).unwrap();
    walker.push_scope(Some(ExprId(2)), &captures, None).unwrap();
    assert_eq!(walker.scopes[1].captures.as_ptr(), locals.as_ptr());
    assert_eq!(walker.scopes[2].captures.as_ptr(), captures.as_ptr());
    let before = budget.usage();
    assert_eq!(walker.resolve_capture(2, 0).unwrap(), Some((0, 7)));
    assert_eq!(budget.usage().work - before.work, 6);
    assert_eq!(budget.usage().storage, before.storage);
    budget.cancel_handle().cancel();
    assert_eq!(walker.resolve_capture(2, 0), Err(CompilerError::Cancelled));
    assert_eq!(walker.scopes.len(), 3);
    assert_eq!(walker.scopes[1].captures.as_ptr(), locals.as_ptr());
    assert_eq!(walker.scopes[2].captures.as_ptr(), captures.as_ptr());
}
