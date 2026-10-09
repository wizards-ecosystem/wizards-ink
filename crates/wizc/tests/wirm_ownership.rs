use wizc::{interp, project, vm};

#[test]
fn discarded_block_result_stays_owned_when_an_inner_close_fails() {
    for fail in [false, true] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/wirm_ownership/discarded_block_result_stays_owned_when_an_inner_close_fails-01.wzi"
            ),
            fail = fail
        );
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "{:?}", checked.module_tables());
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut output = Vec::new();
        let result = vm::run_main(
            &checked,
            &units,
            vec!["main.wzi".into()],
            interp::eval::TEST_SEED,
            &mut output,
        );
        assert_eq!(result.is_err(), fail, "{result:?}");
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed 1\nclosed 2\nclosed 3\n",
            "{result:?}"
        );
    }
}

#[test]
fn failed_mutating_turn_closes_its_linear_binder_before_the_collection() {
    let source = include_str!(
        "fixtures/embedded/programs/wirm_ownership/failed_mutating_turn_closes_its_linear_binder_before_the_collection-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    for compiled in [false, true] {
        let mut output = Vec::new();
        let result = if compiled {
            vm::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            interp::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        };
        assert!(result.is_err());
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed 1\nclosed 2\n",
            "compiled={compiled}: {result:?}"
        );
    }
}

#[test]
fn mutating_iteration_holes_are_removed_before_nominal_cleanup() {
    for (element, values, body, expected, trap) in [
        ("Int", "[1, 2]", "n += 10", "closed [11, 12]\n", false),
        (
            "Int",
            "[1, 2]",
            "n += 10\n let _ = 1 / 0",
            "closed [2]\n",
            true,
        ),
        ("()", "[(), ()]", "let _ = 1 / 0", "closed [()]\n", true),
    ] {
        let source = format!(
            include_str!(
                "fixtures/embedded/templates/wirm_ownership/mutating_iteration_holes_are_removed_before_nominal_cleanup-01.wzi"
            ),
            element = element,
            values = values,
            body = body
        );
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut output = Vec::new();
        let result = vm::run_main(
            &checked,
            &units,
            vec!["main.wzi".to_owned()],
            interp::eval::TEST_SEED,
            &mut output,
        );
        assert_eq!(result.is_err(), trap, "{result:?}");
        assert_eq!(String::from_utf8(output).unwrap(), expected, "{result:?}");
    }
}

#[test]
fn optional_linear_payloads_transfer_and_retire_their_wrappers() {
    let source = include_str!(
        "fixtures/embedded/programs/wirm_ownership/optional_linear_payloads_transfer_and_retire_their_wrappers-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    for compiled in [false, true] {
        let mut output = Vec::new();
        let result = if compiled {
            vm::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            interp::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        };
        assert!(result.is_ok(), "compiled={compiled}: {result:?}");
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed 3\nclosed 2\nclosed 1\n",
            "compiled={compiled}"
        );
    }
}

#[test]
fn mutating_linear_iteration_resolves_its_dynamic_collection_once() {
    for (selected, expected, trap) in [
        ("0", "1\nclosed 12\nclosed 11\n", false),
        ("99", "closed 2\nclosed 1\n", true),
    ] {
        let source = include_str!("fixtures/embedded/templates/wirm_ownership/mutating_linear_iteration_resolves_its_dynamic_collection_once-01.wzi")
        .replace("SELECTED_INDEX", selected);
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
        for compiled in [false, true] {
            let mut output = Vec::new();
            let result = if compiled {
                vm::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".to_owned()],
                    interp::eval::TEST_SEED,
                    &mut output,
                )
            } else {
                interp::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".to_owned()],
                    interp::eval::TEST_SEED,
                    &mut output,
                )
            };
            if trap {
                assert!(result.unwrap_err().contains("out of bounds"));
            } else {
                assert!(result.is_ok(), "compiled={compiled}: {result:?}");
            }
            assert_eq!(
                String::from_utf8(output).unwrap(),
                expected,
                "compiled={compiled}"
            );
        }
    }
}

#[test]
fn copy_index_base_is_seated_before_the_index_consumes_its_ancestor() {
    let source = include_str!(
        "fixtures/embedded/programs/wirm_ownership/copy_index_base_is_seated_before_the_index_consumes_its_ancestor-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    for compiled in [false, true] {
        let mut output = Vec::new();
        let result = if compiled {
            vm::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            interp::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        };
        assert!(result.is_ok(), "compiled={compiled}: {result:?}");
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed\n7\nclosed\n7\n",
            "compiled={compiled}"
        );
    }
}

#[test]
fn consuming_linear_slice_closes_the_unselected_residue() {
    let source = include_str!(
        "fixtures/embedded/programs/wirm_ownership/consuming_linear_slice_closes_the_unselected_residue-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    for compiled in [true, false] {
        let mut output = Vec::new();
        let result = if compiled {
            vm::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            interp::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        };
        assert!(result.is_ok(), "compiled={compiled}: {result:?}");
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "closed 3\nclosed 1\nclosed 2\n",
            "compiled={compiled}"
        );
    }
}

#[test]
fn tuple_assignment_keeps_its_selected_owners() {
    let source = format!(
        "{}{}",
        include_str!("fixtures/embedded/programs/resources/module-01.wzi"),
        include_str!(
            "fixtures/embedded/programs/resources/tuple_assignment_restores_moved_linear_targets-01.wzi"
        )
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    let mut output = Vec::new();
    let failure = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_owned()],
        interp::eval::TEST_SEED,
        &mut output,
    );
    assert!(failure.is_ok(), "{failure:?}");
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "closed old-first\nclosed old-second\nclosed new-second\nclosed new-first\n"
    );
}

#[test]
fn failed_copy_field_inout_preserves_the_nominal_parent() {
    let source = include_str!(
        "fixtures/embedded/programs/wirm_ownership/failed_copy_field_inout_preserves_the_nominal_parent-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    let mut output = Vec::new();
    let failure = vm::run_main(
        &checked,
        &units,
        vec!["main.wzi".to_owned()],
        interp::eval::TEST_SEED,
        &mut output,
    );
    let failure = failure.unwrap_err();
    assert!(failure.contains("division by zero"), "{failure}");
    assert_eq!(String::from_utf8(output).unwrap(), "closed 1\n");
}

#[test]
fn nested_or_patterns_bind_the_selected_alternative() {
    let source = include_str!("fixtures/embedded/programs/pattern_owner/nested_bindings-01.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|m| m.unit()).collect();
    for compiled in [true, false] {
        let mut output = Vec::new();
        let failure = if compiled {
            vm::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        } else {
            interp::run_main(
                &checked,
                &units,
                vec!["main.wzi".to_owned()],
                interp::eval::TEST_SEED,
                &mut output,
            )
        };
        assert!(failure.is_ok(), "{failure:?}");
        assert!(output.is_empty());
    }
}

#[test]
fn copy_inout_seating_preserves_values_and_nominal_failure_observers() {
    let ordinary = include_str!(
        "fixtures/embedded/programs/wirm_ownership/ordinary_inout_seating_reuses_unique_list_backing-01.wzi"
    );
    let aliases = include_str!(
        "fixtures/embedded/programs/wirm_ownership/inout_seating_preserves_shared_list_aliases-01.wzi"
    );
    let mut cases = vec![
        (ordinary.to_owned(), "[1, 2, 3]\n[4, 5, 6]\n", false),
        (
            aliases.to_owned(),
            "[1]\n[1, 2]\n[3]\n[3, 4]\n7\n[7, 8]\n",
            false,
        ),
    ];
    for (body, close_body, expected, fails) in [
        ("()", "()", "closed [1, 2]\n", false),
        ("let _ = 1 / 0", "()", "closed [1]\n", true),
        ("let _ = 1 / 0", "let _ = 1 / 0", "closed [1]\n", true),
    ] {
        cases.push((format!(include_str!("fixtures/embedded/templates/wirm_ownership/nominal_copy_inout_seating_retains_original-01.wzi"), body = body, close_body = close_body), expected, fails));
    }
    for (source, expected, fails) in cases {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked.module_tables()[0].diagnostics
        );
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        for compiled in [false, true] {
            let mut output = Vec::new();
            let result = if compiled {
                vm::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".into()],
                    interp::eval::TEST_SEED,
                    &mut output,
                )
            } else {
                interp::run_main(
                    &checked,
                    &units,
                    vec!["main.wzi".into()],
                    interp::eval::TEST_SEED,
                    &mut output,
                )
            };
            assert_eq!(result.is_err(), fails, "compiled={compiled}: {result:?}");
            assert_eq!(
                String::from_utf8(output).unwrap(),
                expected,
                "compiled={compiled}: {result:?}"
            );
        }
    }
}
