use super::*;

#[test]
fn large_state_merge_is_iterative_and_preserves_every_slot() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let ty = Ty::Int;
            let (left, right) = merge_states(&budget, &ty, 4_096).unwrap();
            let merged = merge(&budget, left, right).unwrap();
            assert_eq!(merged.len(), 4_096);
            for index in 0..merged.len() {
                assert!(merged.status_at(index).is_some());
            }
            assert!(matches!(
                merged.status_at(4_095).map(|status| &status.ownership),
                Some(Ownership::Maybe { .. })
            ));
            merged.finish(&budget).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn large_partial_move_comparison_is_linear_and_iterative() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let mut before = storage::MovedPaths::new(&budget).unwrap();
            let mut after = storage::MovedPaths::new(&budget).unwrap();
            for field in 0..4_096 {
                let at = Span::new(field, field + 1);
                let mut before_path = Path::new(&budget).unwrap();
                before_path.push(&budget, field).unwrap();
                before.insert(&budget, before_path, at).unwrap();
                let mut after_path = Path::new(&budget).unwrap();
                after_path.push(&budget, field).unwrap();
                after.insert(&budget, after_path, at).unwrap();
            }
            assert_eq!(
                after.change_from(&budget, &before, Span::new(0, 0)),
                Ok(None)
            );
            retire::finish(&budget, before, Ok(())).unwrap();
            retire::finish(&budget, after, Ok(())).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_value_contexts_preserve_live_sibling_cleanup_on_default_stack() {
    let ledger =
        include_str!("../../../../tests/fixtures/embedded/programs/resources/module-01.wzi");
    let source = format!(
        "{ledger}\nfn main() uses io {{\nlet first = Ledger(name: \"first\")\n\
         let second = Ledger(name: \"second\")\nclose(first)\n}}"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let world = checked.world;
    let tables = checked.module_tables.remove(0);
    let mut ast = modules[0].ast().clone();
    std::thread::spawn(move || {
        let before = function_plans(&world, &ast, &tables, function);
        let body = world.fn_info(function).body;
        let ExprKind::Block(block) = &ast.expr(body).kind else {
            panic!("function block");
        };
        let mut tail = block.tail.expect("the consuming call is the tail");
        let mut wrappers = Vec::new();
        for _ in 0..2_048 {
            tail = push(
                &mut ast,
                ExprKind::Block(ast::Block {
                    statements: Vec::new(),
                    tail: Some(tail),
                }),
            );
            wrappers.push(ast.expr(tail).span);
        }
        let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else {
            unreachable!();
        };
        block.tail = Some(tail);
        let after = function_plans(&world, &ast, &tables, function);
        assert_eq!(after.0, before.0);
        for (span, drops) in &before.1 {
            assert_eq!(after.1.get(span), Some(drops));
        }
        let sibling = &before.0[&ast.expr(body).span];
        assert_eq!(sibling.len(), 1);
        for span in &wrappers {
            assert_eq!(after.1.get(span), Some(sibling));
        }
        assert_eq!(after.1.len(), before.1.len() + wrappers.len());
    })
    .join()
    .unwrap();
}

#[test]
fn deep_branch_loop_and_closure_contexts_use_the_default_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let (ast, body) = mixed_shape(1_024);
        let tables = ModuleTables::default();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut output = ModuleOutput::new(&budget).unwrap();
        let mut walk = Walk::new(
            &budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )
        .unwrap();
        walk.open_block().unwrap();
        let flow = walk.expr(body).unwrap();
        assert!(flow == Flow::Normal);
        walk.leave_block(flow, ast.expr(body).span, None).unwrap();
        assert!(walk.block_starts.is_empty());
        assert!(walk.loop_floors.is_empty());
        assert!(walk.loop_exits.is_empty());
        walk.finish().unwrap();
        assert!(output.diagnostics.as_slice().is_empty());
        assert!(output.drops.values.is_empty());
        assert!(output.unwind_drops.values.is_empty());
        let published = publish_single_output(&budget, output);
        assert!(published.diagnostics.is_empty());
        assert!(published.drops.is_empty());
        assert!(published.unwind_drops.is_empty());
    })
    .join()
    .unwrap();
}
