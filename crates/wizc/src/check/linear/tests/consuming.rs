use super::*;

#[test]
fn consuming_cursor_has_separate_exhaustion_and_jump_cleanup() {
    for body in [
        "close(token)",
        "continue",
        "break",
        "return",
        "panic(\"stop\")",
    ] {
        let source = format!(
            "resource Token {{ n: Int }}\n\
             fn close(token: Token) {{ match token {{ Token(n: _) => {{}} }} }}\n\
             fn main() {{\nlet outer = Token(n: 0)\n\
             for token in [Token(n: 1), Token(n: 2)] {{ {body} }}\n}}\n"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "{:?}", checked.module_tables());
        let ast = modules[0].ast();
        let tables = &checked.module_tables()[0];
        let statement = ast
            .exprs
            .iter()
            .filter_map(|expr| match &expr.kind {
                ExprKind::Block(block) => Some(&block.statements),
                _ => None,
            })
            .flatten()
            .find(|statement| matches!(statement.kind, StmtKind::Loop(_)))
            .unwrap();
        let StmtKind::Loop(ast::LoopKind::Iter { iterable, .. }) = statement.kind else {
            unreachable!()
        };
        let cursor = tables.iter_slots[&iterable];
        assert_eq!(tables.drops[&statement.span].len(), 1, "{body}");
        let drop = &tables.drops[&statement.span][0];
        assert_eq!(drop.slot, cursor, "{body}");
        assert!(drop.moved.is_empty());
        let unwind = &tables.unwind_drops[&statement.span];
        assert_eq!(unwind.len(), 1, "{body}");
        assert_ne!(unwind[0].slot, cursor, "{body}");
        for expression in &ast.exprs {
            if matches!(expression.kind, ExprKind::Break | ExprKind::Return(_)) {
                assert_eq!(
                    tables.drops[&expression.span]
                        .iter()
                        .filter(|drop| drop.slot == cursor)
                        .count(),
                    1,
                    "{body}"
                );
            }
        }
    }
}

#[test]
fn consuming_cursor_cleanup_observes_every_stop() {
    let source = "resource Token { n: Int }\n\
        fn close(token: Token) { match token { Token(n: _) => {} } }\n\
        fn main() { for token in [Token(n: 1)] { close(token) } }\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let function = main_function(&checked);
    let body = checked.world.fn_info(function).body;
    let before = LinearSnapshot::of(&checked.module_tables[0]);
    let exercise = |budget: &dyn Budget| {
        let mut output = ModuleOutput::new(budget)?;
        let mut walk = Walk::new(
            budget,
            &checked.world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            modules[0].ast(),
            &checked.module_tables[0],
            &mut output,
        )?;
        walk.enter_fn(function)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, modules[0].ast().expr(body).span, Some(body))?;
        walk.finish()?;
        assert!(output.diagnostics.as_slice().is_empty());
        for (span, drops) in &output.drops.values {
            assert_eq!(
                drops.iter().collect::<Vec<_>>(),
                checked.module_tables[0].drops[span]
                    .iter()
                    .collect::<Vec<_>>()
            );
        }
        retire::finish(budget, output, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        assert_eq!(
            exercise(&limited(work, storage, usage.diagnostics)).is_ok(),
            success
        );
    }
    assert_every_stop(&exercise, || {
        assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
    });
}
