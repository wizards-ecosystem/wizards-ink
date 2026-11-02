use super::*;

fn source_diagnostics(source: &str) -> Vec<Diagnostic> {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    crate::project::check_modules(&modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().cloned())
        .collect()
}

fn codes(source: &str) -> Vec<&'static str> {
    source_diagnostics(source)
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn focused_language_rules_survive_the_flat_resource_control_port() {
    let loop_shared = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-01.wzi"
    );
    let loop_fresh = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-02.wzi"
    );
    let alias_distinct = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-02.wzi"
    );
    let callback = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/concrete_callbacks_keep_their_exact_owner_facts-01.wzi"
    );
    let map = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/duplicate_map_key_cleanup_has_the_task_owner_that_runs_it-01.wzi"
    );
    let cleanup = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/cleanup_uses_only_each_live_resource_leaf-01.wzi"
    );
    let panic_only = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-01.wzi"
    );
    let cancellation_cleanup = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-03.wzi"
    );

    assert!(codes(loop_shared).contains(&"nondeterministic-channel"));
    assert!(codes(loop_fresh).is_empty());
    assert!(codes(ALIASED).contains(&"deterministic-channel-aliased"));
    assert!(codes(alias_distinct).is_empty());
    assert!(codes(callback).is_empty());
    assert!(codes(map).contains(&"nondeterministic-channel"));
    assert!(codes(cleanup).is_empty());
    assert!(codes(panic_only).is_empty());
    assert!(codes(cancellation_cleanup).contains(&"nondeterministic-driver"));
}

#[test]
fn recursive_walks_are_bounded_across_the_call_path() {
    const FIXTURES: [(&str, &[&str]); 7] = [
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-01.wzi"
            ),
            &["deterministic-channel-unknown"],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-02.wzi"
            ),
            &[],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-03.wzi"
            ),
            &[],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-04.wzi"
            ),
            &[],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-05.wzi"
            ),
            &[],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-06.wzi"
            ),
            &["deterministic-channel-unknown"],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/recursive_walks_are_bounded_across_the_call_path-07.wzi"
            ),
            &["deterministic-channel-unknown"],
        ),
    ];
    for (source, expected) in FIXTURES {
        assert_eq!(codes(source), expected);
        let measured = CompilerControl::new(CompilerProfile::default());
        let mut fixture = Fixture::new(source);
        fixture.run(&measured).unwrap();
        let work = measured.usage().work;
        assert!(work < 100_000_000, "{work}");
    }
}

#[test]
fn a_type_with_many_paths_stops_at_the_projection_bound() {
    const FIXTURES: [(&str, &[&str]); 3] = [
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/a_type_with_many_paths_stops_at_the_projection_bound-01.wzi"
            ),
            &[],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/a_type_with_many_paths_stops_at_the_projection_bound-02.wzi"
            ),
            &["nondeterministic-scope"],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/determinism/a_type_with_many_paths_stops_at_the_projection_bound-03.wzi"
            ),
            &["deterministic-channel-unknown"],
        ),
    ];
    for (source, expected) in FIXTURES {
        assert_eq!(codes(source), expected);
        let measured = CompilerControl::new(CompilerProfile::default());
        let mut fixture = Fixture::new(source);
        fixture.run(&measured).unwrap();
        let work = measured.usage().work;
        assert!(work < 10_000_000, "{work}");
    }
}

#[test]
fn a_lone_assignment_target_runs_before_its_value() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_lone_assignment_target_runs_before_its_value-01.wzi"
    );
    assert_eq!(codes(source), ["nondeterministic-channel"]);
}

#[test]
fn a_return_or_try_out_of_a_for_inout_writes_its_element_back() {
    let returned = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-01.wzi"
    );
    assert_eq!(codes(returned), ["nondeterministic-channel"]);
    let tried = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-02.wzi"
    );
    assert_eq!(codes(tried), ["nondeterministic-channel"]);
    let written = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-03.wzi"
    );
    assert!(codes(written).is_empty(), "{:?}", codes(written));
    let later_turn_returned = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-04.wzi"
    );
    assert_eq!(codes(later_turn_returned), ["nondeterministic-channel"]);
    let later_turn_tried = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-05.wzi"
    );
    assert_eq!(codes(later_turn_tried), ["nondeterministic-channel"]);
    let later_turn_then_panic = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/a_return_or_try_out_of_a_for_inout_writes_its_element_back-06.wzi"
    );
    assert_eq!(codes(later_turn_then_panic), ["nondeterministic-channel"]);
}

#[test]
fn an_inout_value_with_no_channel_stays_known() {
    let untouched = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/an_inout_value_with_no_channel_stays_known-01.wzi"
    );
    assert!(codes(untouched).is_empty(), "{:?}", codes(untouched));
    let cleared = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/an_inout_value_with_no_channel_stays_known-02.wzi"
    );
    assert!(codes(cleared).is_empty(), "{:?}", codes(cleared));
    let conflict = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/an_inout_value_with_no_channel_stays_known-03.wzi"
    );
    assert_eq!(codes(conflict), ["nondeterministic-channel"]);
}

#[test]
fn nested_map_entries_do_not_join_outer_duplicate_key_cleanup() {
    let source = r"
resource Marker {
    channel: Channel<Int>
}

fn close(Marker(channel: channel): Marker) {
    channel.send(1)
}

fn consume(Marker(channel: _channel): Marker) {}

fn consume_map(input: Map<Int, Marker?>) {
    var map = input
    match map.remove(1) {
        Some(Some(marker)) => consume(marker)
        Some(None) => {}
        None => {}
    }
}

fn main() {
    let displaced: Channel<Int> = channel(2)
    let retained: Channel<Int> = channel(2)
    scope deterministic {
        let builder = spawn {
            var map: Map<Int, Map<Int, Marker?>> = [
                1: [1: Some(Marker(channel: displaced))],
                1: [1: Some(Marker(channel: retained))],
            ]
            match map.remove(1) {
                Some(inner) => consume_map(inner)
                None => {}
            }
        }
        let displaced_worker = spawn displaced.send(2)
        let retained_worker = spawn retained.send(2)
        builder.join()
        displaced_worker.join()
        retained_worker.join()
    }
}
";

    let diagnostics = source_diagnostics(source);
    let conflicts: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "nondeterministic-channel")
        .collect();
    assert_eq!(conflicts.len(), 1, "{diagnostics:#?}");
    assert!(
        conflicts[0]
            .labels
            .iter()
            .any(|label| label.span.text(source).contains("displaced.send(2)")),
        "{diagnostics:#?}"
    );
    assert!(
        conflicts[0]
            .labels
            .iter()
            .all(|label| !label.span.text(source).contains("retained.send(2)")),
        "{diagnostics:#?}"
    );
}

#[test]
fn repeated_analysis_publishes_identical_diagnostics() {
    let mut first = Fixture::new(ALIASED);
    let first_budget = CompilerControl::new(CompilerProfile::default());
    first.run(&first_budget).unwrap();

    let mut second = Fixture::new(ALIASED);
    let second_budget = CompilerControl::new(CompilerProfile::default());
    second.run(&second_budget).unwrap();

    assert_eq!(first.diagnostics(), second.diagnostics());
    assert_eq!(first_budget.usage(), second_budget.usage());
}

#[test]
fn deep_types_and_callable_captures_use_the_ordinary_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let mut workspace = Workspace::new(&budget).unwrap();
            let mut ty = Ty::Chan(Box::new(Ty::Int));
            for _ in 0..4_096 {
                ty = Ty::List(Box::new(ty));
            }
            assert!(shapes::may_hold(&budget, &workspace, &ty).unwrap());

            let module = ModuleId(world::STD_MODULES as u32);
            let mut callable = workspace
                .callable_single(&budget, CallableTarget::Named(FnId(0)))
                .unwrap();
            for depth in 0..4_096 {
                let mut captures = BindingBatch::new(&budget).unwrap();
                captures.push_capture(&budget, None, callable).unwrap();
                callable = workspace
                    .callable_closure(&budget, module, ExprId(depth), captures)
                    .unwrap();
            }
            let (targets, unknown) = workspace.callable_info(callable);
            assert_eq!(targets.len, 1);
            assert!(!unknown);
            assert!(matches!(
                workspace.callable_target(targets, 0),
                CallableTarget::Closure {
                    expr: ExprId(4095),
                    ..
                }
            ));
            retire::finish(&budget, workspace, Ok(())).unwrap();
            drop(ty);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deeply_nested_borrowed_ast_keeps_helper_owner_semantics() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    let fixture = Fixture::new(source);
    let mut asts: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast().clone()))
        .collect();
    let body_info = fixture
        .world
        .fns
        .iter()
        .find(|info| info.name == "produce")
        .unwrap();
    let module_index = body_info.module.0 as usize - world::STD_MODULES;
    let body = body_info.body;
    let mut inside = ExprId(asts[module_index].1.exprs.len() as u32);
    let original = asts[module_index].1.expr(body).clone();
    asts[module_index].1.exprs.push(original);
    for depth in 0..4_096 {
        let wrapper = ExprId(asts[module_index].1.exprs.len() as u32);
        asts[module_index].1.exprs.push(ast::Expr {
            kind: ExprKind::Block(ast::Block {
                statements: Vec::new(),
                tail: Some(inside),
            }),
            span: Span::new(100_000 + depth * 2, 100_001 + depth * 2),
        });
        inside = wrapper;
    }
    asts[module_index].1.exprs[body.0 as usize].kind = ExprKind::Block(ast::Block {
        statements: Vec::new(),
        tail: Some(inside),
    });
    let Fixture {
        world,
        tables,
        effects,
        ..
    } = fixture;

    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            let modules: Vec<_> = asts
                .iter()
                .map(|(name, module)| (name.clone(), module))
                .collect();
            let mut tables = tables;
            let storage = table_storage(tables.len());
            let budget = CompilerControl::new(CompilerProfile::default());
            check(
                &budget,
                &world,
                &modules,
                &mut tables,
                &storage,
                &effects,
                None,
            )
            .unwrap();
            let found: Vec<_> = tables
                .iter()
                .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
                .collect();
            assert!(found.contains(&"nondeterministic-channel"), "{found:?}");
        })
        .unwrap()
        .join()
        .unwrap();
}
