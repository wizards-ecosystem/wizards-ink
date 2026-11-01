use super::*;

use crate::check::IndexKind;
use crate::project;
use crate::vm::code::{Callee, ParamDecl};

fn compiled(source: &str) -> Program {
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty())
    );
    let units = modules
        .iter()
        .map(|module| module.unit())
        .collect::<Vec<_>>();
    compile(&checked, &units).expect("valid program")
}

#[test]
fn enum_arities_match_all_checked_declarations_before_and_after_optimization() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = super::lower(&checked, &units).unwrap();
    let expected: Vec<Vec<u32>> = checked
        .world
        .enums
        .iter()
        .map(|info| {
            info.variants
                .iter()
                .map(|(_, payload)| u32::try_from(payload.len()).unwrap())
                .collect()
        })
        .collect();
    assert_eq!(program.enum_variant_arities, expected);
    for (name, arities) in [
        ("Option", vec![1, 0]),
        ("Desc", vec![1]),
        ("Color", vec![0, 1]),
    ] {
        let id = checked
            .world
            .enums
            .iter()
            .position(|info| info.name == name)
            .unwrap();
        assert_eq!(program.enum_variant_arities[id], arities);
    }
    assert_eq!(
        super::validate_enum_variant_arities(&checked, &program),
        Ok(())
    );
    crate::vm::memory::optimize(&mut program);
    assert_eq!(program.enum_variant_arities, expected);
    assert_eq!(
        super::validate_enum_variant_arities(&checked, &program),
        Ok(())
    );
    let index = checked
        .world
        .enums
        .iter()
        .position(|info| info.name == "Option")
        .unwrap();
    program.enum_variant_arities[index][0] = 0;
    assert!(super::validate_enum_variant_arities(&checked, &program).is_err());
    program.enum_variant_arities = expected;
    program.enum_variant_arities.pop();
    assert!(super::validate_enum_variant_arities(&checked, &program).is_err());
}

#[test]
fn finite_scalar_fixture_validates_before_and_after_optimization() {
    let source = include_str!("../../../tests/fixtures/g023/native-translation.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = super::lower(&checked, &units).unwrap();
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    for body in program
        .bodies
        .iter()
        .filter(|body| body.name == "unit_value")
    {
        assert!(matches!(body.code.as_slice(), [Op::Unit(0), Op::Return(0)]));
        assert_eq!(body.scalar_results[0], Some(ScalarType::Unit));
    }
    crate::vm::memory::optimize(&mut program);
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
}

#[test]
fn optional_resource_moves_validate_before_and_after_strengthening() {
    let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn main() uses io {
 let first = Some(Token(n: 1)) ?? Token(n: 9)
 let absent: Option<Token> = None
 let second = absent ?? Token(n: 2)
 let present = Some(Token(n: 3))
 let _ = present?.close()
 let missing: Option<Token> = None
 let _ = missing?.close()
}
"#;
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = lower(&checked, &units).unwrap();
    for optimized in [false, true] {
        if optimized {
            crate::vm::memory::optimize(&mut program);
        }
        let result = crate::vm::verify::verify(&program);
        let main = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .unwrap();
        assert!(
            result.is_ok(),
            "optimized={optimized}: {result:?}\n{:#?}\n{:#?}",
            main.code,
            program.cleanups
        );
    }
}

#[test]
fn retained_corpus_moves_validate_at_both_ownership_boundaries() {
    let cases = [
        (
            "crates/wizc/tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-02.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/an_explicit_argument_skips_its_default_and_preserves_successful_writeback-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/guest_depth_calls/an_explicit_argument_skips_its_default_and_preserves_successful_writeback-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/a_failed_later_default_cleans_completed_defaults_and_caller_owners-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/guest_depth_calls/a_failed_later_default_cleans_completed_defaults_and_caller_owners-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/a_partial_default_constructor_cleans_its_completed_field_before_caller_owners-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/guest_depth_calls/a_partial_default_constructor_cleans_its_completed_field_before_caller_owners-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/guest_depth_calls/defaults_and_named_arguments_keep_source_acquisition_order-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/guest_depth_calls/defaults_and_named_arguments_keep_source_acquisition_order-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/a_mock_conforms_beside_the_real_implementation-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/interfaces/an_iterator_is_a_conformance_not_a_privilege-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/termination/exit_during_a_later_operand_cleans_an_owned_temporary-01.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/termination/exit_during_a_later_operand_cleans_an_owned_temporary-01.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/traits/a_generic_needs_a_show_bound_to_interpolate-02.wzi"
            ),
        ),
        (
            "crates/wizc/tests/fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-03.wzi",
            include_str!(
                "../../../tests/fixtures/embedded/programs/vm/a_place_is_taken_only_when_nothing_else_can_run-03.wzi"
            ),
        ),
        (
            "examples/v0.2/traits.wzi",
            include_str!("../../../../../examples/v0.2/traits.wzi"),
        ),
        (
            "ledger::a_failed_assertion_closes_what_it_leaves-0",
            concat!(
                include_str!("../../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                include_str!(
                    "../../../tests/fixtures/embedded/programs/resources/a_failed_assertion_closes_what_it_leaves-01.wzi"
                ),
            ),
        ),
        (
            "ledger::temporary_cleanup_uses_the_normal_suppression_and_ordering_rules-0",
            concat!(
                include_str!("../../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                include_str!(
                    "../../../tests/fixtures/embedded/programs/resources/owned_expression_temporaries_are_cleaned-03.wzi"
                ),
            ),
        ),
        (
            "ledger::tuple_assignment_preserves_linear_ownership-1",
            concat!(
                include_str!("../../../tests/fixtures/embedded/programs/resources/module-01.wzi"),
                include_str!(
                    "../../../tests/fixtures/embedded/programs/resources/tuple_assignment_preserves_linear_ownership-02.wzi"
                ),
            ),
        ),
        (
            "examples/v0.3/interfaces.wzi",
            include_str!("../../../../../examples/v0.3/interfaces.wzi"),
        ),
    ];
    let mut failures = Vec::new();
    for (name, source) in cases {
        let module = project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
        assert!(module.syntax_diagnostics().is_empty(), "{name}");
        let modules = project::with_prelude(vec![module]).unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "{name}");
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let mut program = lower(&checked, &units).unwrap();
        for optimized in [false, true] {
            if optimized {
                crate::vm::memory::optimize(&mut program);
            }
            if let Err(error) = crate::vm::verify::verify(&program) {
                let mut details = vec![format!(
                    "fixture={name} optimized={optimized} error={error:?}"
                )];
                if let crate::interp::ExecutionError::InvalidBytecode {
                    body: Some(body),
                    pc: Some(_),
                    ..
                } = &error
                {
                    let body = &program.bodies[*body as usize];
                    details.push(format!(
                        "body={} params={:?} captures={:?}",
                        body.name, body.params, body.captures
                    ));
                    for index in 0..body.code.len() {
                        details.push(format!(
                            "pc={index} op={:?} class={:?} plan={:?}",
                            body.code[index],
                            body.result_ownership[index],
                            program.cleanups[body.unwind[index] as usize]
                        ));
                    }
                }
                failures.push(details.join("\n"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn dictionary_calls_keep_the_formal_lexical_contract_and_hidden_witnesses() {
    let program = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi"
    ));
    let body = program
        .bodies
        .iter()
        .find(|body| body.name == "quadruple")
        .expect("generic body");
    let declarations: Vec<_> = body
        .code
        .iter()
        .filter_map(|op| match op {
            Op::Call(_, Callee::Dictionary(index), ..) => {
                Some(&program.dictionary_calls[*index as usize])
            }
            _ => None,
        })
        .collect();
    assert!(!declarations.is_empty());
    assert!(
        declarations
            .iter()
            .all(|declaration| declaration.params[0].ownership == OwnershipClass::Linear)
    );
    assert!(declarations.iter().any(|declaration| {
        program
            .body(program.fns[declaration.function.0 as usize])
            .params[0]
            .ownership
            == OwnershipClass::None
    }));
    assert!(
        program
            .dictionary_calls
            .iter()
            .any(|declaration| declaration.params.len() == 2
                && declaration.params[1]
                    == ParamDecl {
                        mode: ParamMode::ByValue,
                        ownership: OwnershipClass::Counted
                    })
    );
    for declaration in &program.dictionary_calls {
        let concrete = &program
            .body(program.fns[declaration.function.0 as usize])
            .params;
        assert_eq!(declaration.params.len(), concrete.len());
        assert!(
            declaration
                .params
                .iter()
                .zip(concrete)
                .all(|(erased, concrete)| erased.mode == concrete.mode)
        );
    }
    let nested = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-01.wzi"
    ));
    assert!(
        nested
            .bodies
            .iter()
            .filter(|body| body.site.is_some())
            .any(|body| body
                .code
                .iter()
                .any(|op| matches!(op, Op::Call(_, Callee::Dictionary(_), ..))))
    );
}

#[test]
fn stable_repeated_arguments_still_borrow_after_value_lowering() {
    let program = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/concurrency/one_local_passed_twice_keeps_its_borrowed_argument_alive-01.wzi"
    ));
    let main = program
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    assert_eq!(
        main.code
            .iter()
            .filter(|op| matches!(
                op,
                Op::Load(
                    _,
                    Operand {
                        mode: OperandMode::Borrow,
                        ..
                    }
                )
            ))
            .count(),
        2,
    );
}

#[test]
fn deep_block_continuations_preserve_body_metadata_on_an_ordinary_stack() {
    std::thread::spawn(|| {
        let module = project::analyze_source(
            "main",
            "main.wzi",
            "fn value() -> Int { 0 }\nfn main() {}\n".to_string(),
        )
        .unwrap();
        let modules = project::with_prelude(vec![module]).unwrap();
        let mut checked = project::check_modules(&modules, 0).unwrap();
        assert!(
            !checked.has_errors(),
            "{:?}",
            checked
                .module_tables
                .iter()
                .map(|tables| &tables.diagnostics)
                .collect::<Vec<_>>()
        );
        let function = checked
            .world
            .fns
            .iter()
            .find(|info| info.name == "value")
            .unwrap();
        let module = function.module;
        let body = function.body;
        let index = module.0 as usize - crate::check::world::STD_MODULES;
        let baseline = {
            let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            let program = compile_validated(&checked, &units).unwrap();
            format!(
                "{:?}",
                program
                    .bodies
                    .iter()
                    .find(|body| body.name == "value")
                    .unwrap()
            )
        };
        let mut ast = modules[index].ast().clone();
        let ExprKind::Block(block) = &ast.expr(body).kind else {
            panic!("function block")
        };
        let mut tail = block.tail.unwrap();
        let span = ast.expr(tail).span;
        for _ in 0..20_000 {
            let next = ExprId(ast.exprs.len() as u32);
            ast.exprs.push(ast::Expr {
                kind: ExprKind::Block(ast::Block {
                    statements: Vec::new(),
                    tail: Some(tail),
                }),
                span,
            });
            checked.module_tables[index].expr_tys.insert(next, Ty::Int);
            tail = next;
        }
        let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else {
            unreachable!()
        };
        block.tail = Some(tail);
        let mut units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        units[index] = ModuleUnit::unbound(
            modules[index].name.clone(),
            modules[index].path.clone(),
            &modules[index].source,
            &ast,
        );
        let program = compile_validated(&checked, &units).unwrap();
        let compiled = program
            .bodies
            .iter()
            .find(|body| body.name == "value")
            .unwrap();
        assert_eq!(format!("{compiled:?}"), baseline);
    })
    .join()
    .unwrap();
}

#[test]
fn call_and_index_continuations_keep_evaluation_order_on_an_ordinary_stack() {
    std::thread::spawn(|| {
            const DEPTH: usize = 1_000;
            let module = project::analyze_source(
                "main", "main.wzi",
                "fn id(value: Int) -> Int { value }\nfn value(values: List<Int>) -> Int { id(values[0]) }\nfn main() {}\n".to_string(),
            ).unwrap();
            let modules = project::with_prelude(vec![module]).unwrap();
            let mut checked = project::check_modules(&modules, 0).unwrap();
            assert!(!checked.has_errors(), "{:?}", checked.module_tables.iter().map(|tables| &tables.diagnostics).collect::<Vec<_>>());
            let function = checked.world.fns.iter().find(|info| info.name == "value").unwrap();
            let module = function.module;
            let body = function.body;
            let index = module.0 as usize - crate::check::world::STD_MODULES;
            let mut ast = modules[index].ast().clone();
            let ExprKind::Block(block) = &ast.expr(body).kind else { panic!("function block") };
            let outer = block.tail.unwrap();
            let ExprKind::Call { callee, args, .. } = ast.expr(outer).kind.clone() else { panic!("identity call") };
            let original_index = args[0].value;
            let ExprKind::Index { base, index: mut inner } = ast.expr(original_index).kind else { panic!("index expression") };
            let span = ast.expr(original_index).span;
            let call_resolutions = checked.module_tables[index].call_resolutions[&outer].clone();
            for _ in 0..DEPTH {
                let access = ExprId(ast.exprs.len() as u32);
                ast.exprs.push(ast::Expr { kind: ExprKind::Index { base, index: inner }, span });
                checked.module_tables[index].expr_tys.insert(access, Ty::Int);
                checked.module_tables[index].index_kind.insert(access, IndexKind::ListIndex);
                let call = ExprId(ast.exprs.len() as u32);
                ast.exprs.push(ast::Expr { kind: ExprKind::Call { callee, type_args: Vec::new(), args: vec![ast::Arg { label: None, value: access, by_ref: false, base: false }] }, span });
                checked.module_tables[index].expr_tys.insert(call, Ty::Int);
                checked.module_tables[index].call_resolutions.insert(call, call_resolutions.clone());
                inner = call;
            }
            let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else { unreachable!() };
            block.tail = Some(inner);
            let mut units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
            units[index] = ModuleUnit::unbound(
                modules[index].name.clone(),
                modules[index].path.clone(),
                &modules[index].source,
                &ast,
            );
            let program = compile_validated(&checked, &units).unwrap();
            let body = program.bodies.iter().find(|body| body.name == "value").unwrap();
            let order: Vec<_> = body.code.iter().filter_map(|op| match op {
                Op::ReadPath(_, Operand { mode: OperandMode::Copy | OperandMode::Move, .. }) => Some("index"),
                Op::Call(..) => Some("call"),
                _ => None,
            }).collect();
            assert_eq!(order.len(), DEPTH * 2);
            assert!(order.chunks_exact(2).all(|pair| pair == ["index", "call"]));
        }).join().unwrap();
}

#[test]
fn instruction_scalar_facts_do_not_leak_between_reused_temporaries() {
    let program = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/vm/native_wrapper_projection_uses_pointwise_scalar_proof-01.wzi"
    ));
    let mut scalar_field = false;
    let mut object_wrapper = false;
    for body in &program.bodies {
        assert_eq!(body.code.len(), body.scalar_results.len());
        for (op, scalar) in body.code.iter().zip(&body.scalar_results) {
            if matches!(
                op,
                Op::Load(
                    _,
                    Operand {
                        place: Place {
                            root: Root::Local(_),
                            path
                        },
                        mode: OperandMode::Copy | OperandMode::Move
                    }
                ) if program.paths[*path as usize] == [Proj::Field(0)]
            ) {
                scalar_field |= *scalar == Some(ScalarType::Int);
                object_wrapper |= scalar.is_none();
            }
        }
    }
    assert!(scalar_field);
    assert!(object_wrapper);
}

#[test]
fn pattern_projections_of_scalar_payloads_record_their_scalar_results() {
    fn projected(program: &Program, name: &str) -> Vec<Option<ScalarType>> {
        let body = program
            .bodies
            .iter()
            .find(|body| body.name == name)
            .expect("named body");
        body.code
            .iter()
            .zip(&body.scalar_results)
            .filter(|(op, _)| {
                matches!(
                    op,
                    Op::Load(
                        _,
                        Operand {
                            place: Place { path, .. },
                            mode: OperandMode::Copy | OperandMode::Move,
                        }
                    ) if *path != 0
                )
            })
            .map(|(_, scalar)| *scalar)
            .collect()
    }

    let enums = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-01.wzi"
    ));
    assert_eq!(projected(&enums, "first"), [Some(ScalarType::Int)]);
    let describe = projected(&enums, "describe");
    assert_eq!(
        describe
            .iter()
            .filter(|scalar| **scalar == Some(ScalarType::Int))
            .count(),
        3
    );
    assert_eq!(describe.iter().filter(|scalar| scalar.is_none()).count(), 2);

    let structs = compiled(include_str!(
        "../../../tests/fixtures/embedded/programs/native_agreement/a_pattern_payload_keeps_its_scalar_kind-02.wzi"
    ));
    assert_eq!(
        projected(&structs, "measure"),
        [None, Some(ScalarType::Float), Some(ScalarType::Bool)]
    );
}

#[test]
fn body_results_retain_declared_scalar_representations() {
    let program = compiled(
        r#"
struct Parcel { value: Int }
fn int_value() -> Int { 1 }
fn float_value() -> Float { 1.0 }
fn bool_value() -> Bool { true }
fn unit_value() {}
fn parcel() -> Parcel { Parcel(value: 1) }
fn main() {}
"#,
    );
    let result = |name: &str| {
        program
            .bodies
            .iter()
            .find(|body| body.name == name)
            .expect("body")
            .result_scalar
    };
    assert_eq!(result("int_value"), Some(ScalarType::Int));
    assert_eq!(result("float_value"), Some(ScalarType::Float));
    assert_eq!(result("bool_value"), Some(ScalarType::Bool));
    assert_eq!(result("unit_value"), Some(ScalarType::Unit));
    assert_eq!(result("parcel"), None);
}

#[test]
fn map_literals_plan_collision_cleanup_only_for_linear_values() {
    let cleanup_flag = |source: &str| {
        let program = compiled(source);
        program
            .bodies
            .iter()
            .flat_map(|body| &body.code)
            .find_map(|op| match op {
                Op::MapLit(_, _, _, cleanup_displaced) => Some(*cleanup_displaced),
                _ => None,
            })
            .expect("map literal")
    };

    assert!(!cleanup_flag(
        r#"
fn main() {
    let values = [1: [1, 2], 1: [3, 4]]
    let _ = values
}
"#,
    ));
    assert!(cleanup_flag(
        r#"
resource Token { id: Int }
fn close(Token(id: _): Token) {}
fn main() {
    let values = [1: Token(id: 1), 1: Token(id: 2)]
    let _ = values
}
"#,
    ));
}

#[test]
fn captured_dictionary_and_empty_generic_variant_keep_canonical_classes() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/fmt/interface_declarations_format_idempotently-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = lower(&checked, &units).unwrap();
    for optimized in [false, true] {
        if optimized {
            crate::vm::memory::optimize(&mut program);
        }
        let mut captured = 0;
        let mut empty_generic = 0;
        for body in &program.bodies {
            for (pc, op) in body.code.iter().enumerate() {
                if let Op::Load(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Capture(index),
                                path: 0,
                            },
                        ..
                    },
                ) = op
                {
                    assert_eq!(
                        body.result_ownership[pc],
                        body.captures[*index as usize].ownership
                    );
                    captured += 1;
                }
                if let Op::VariantRef(dst, enumeration, variant) = op
                    && checked.world.enum_info(*enumeration).variants[*variant as usize]
                        .1
                        .is_empty()
                    && body.name == "map"
                    && body
                        .params
                        .first()
                        .is_some_and(|param| param.ownership == OwnershipClass::Linear)
                {
                    assert_eq!(body.result_ownership[pc], OwnershipClass::Linear);
                    assert!(body.code.iter().enumerate().any(|(some_pc, other)| matches!(other, Op::Call(result, Callee::Variant(same, _), ..) if result == dst && same == enumeration) && body.result_ownership[some_pc] == OwnershipClass::Linear));
                    empty_generic += 1;
                }
            }
        }
        assert!(captured > 0, "optimized={optimized}");
        assert!(empty_generic > 0, "optimized={optimized}");
    }
}

#[test]
fn nominal_resource_dictionary_inout_uses_canonical_erased_requirements() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/guest_depth_vm/nominal_resource_dictionary_inout_preserves_success_and_abnormal_ownership-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = lower(&checked, &units).unwrap();
    for optimized in [false, true] {
        if optimized {
            crate::vm::memory::optimize(&mut program);
        }
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        let invoke = program
            .bodies
            .iter()
            .find(|body| body.name == "invoke")
            .unwrap();
        let mut concrete = Vec::new();
        for op in &invoke.code {
            if let Op::Call(_, Callee::Dictionary(index), _, _, table) = *op {
                let declaration = &program.dictionary_calls[index as usize];
                assert_eq!(declaration.params[0].mode, ParamMode::Inout);
                assert_eq!(declaration.params[0].ownership, OwnershipClass::Linear);
                let target = program.body(program.fns[declaration.function.0 as usize]);
                concrete.push(target.params[0].ownership);
                let writebacks = &program.writebacks[table as usize];
                assert_eq!(writebacks.len(), 1);
                assert_eq!(writebacks[0].param, 0);
                assert_eq!(writebacks[0].ownership, OwnershipClass::Linear);
                assert_eq!(writebacks[0].source.mode, OperandMode::Move);
            }
        }
        assert!(concrete.contains(&OwnershipClass::None));
        assert!(concrete.contains(&OwnershipClass::Counted));
        assert!(concrete.contains(&OwnershipClass::Linear));
    }
}

#[test]
fn spawned_scalar_capture_keeps_its_native_preload_type() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/concurrency/a_resource_limit_in_a_childs_first_chunk_matches_the_vm-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let main_module = checked.world.fns[checked.main_fn().unwrap().0 as usize].module;
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = lower(&checked, &units).unwrap();
    for optimized in [false, true] {
        if optimized {
            crate::vm::memory::optimize(&mut program);
        }
        assert_eq!(crate::vm::verify::verify(&program), Ok(()));
        let mut preloads = 0;
        for body in &program.bodies {
            if body.module != main_module || body.site.is_none() {
                continue;
            }
            for (pc, op) in body.code.iter().enumerate() {
                if let Op::Load(
                    dst,
                    Operand {
                        place:
                            Place {
                                root: Root::Capture(index),
                                path: 0,
                            },
                        mode: OperandMode::Copy,
                    },
                ) = *op
                {
                    assert_eq!(
                        body.captures[index as usize].ownership,
                        OwnershipClass::None
                    );
                    assert_eq!(body.result_ownership[pc], OwnershipClass::None);
                    assert_eq!(body.scalar_results[pc], Some(ScalarType::Int));
                    assert_eq!(body.scalar_types[dst as usize], Some(ScalarType::Int));
                    assert!(body.scalar[dst as usize]);
                    preloads += 1;
                }
            }
        }
        assert!(preloads > 0, "optimized={optimized}");
    }
}

#[test]
fn scalar_inout_calls_retain_typed_arguments_before_and_after_optimization() {
    let source = include_str!("../../../../../examples/v0.1/inout.wzi");
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = lower(&checked, &units).unwrap();
    for optimized in [false, true] {
        if optimized {
            crate::vm::memory::optimize(&mut program);
        }
        assert_eq!(
            crate::vm::verify::verify(&program),
            Ok(()),
            "optimized={optimized}: {:?}",
            (
                &program.bodies[2].code,
                &program.bodies[2].scalar_results,
                &program.bodies[2].scalar_types,
                &program.writebacks
            )
        );
    }
}

#[test]
fn dictionary_and_compound_assignment_loads_declare_counted() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/vm/dictionary_and_compound_assignment_loads_declare_counted-01.wzi"
    );
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = lower(&checked, &units).unwrap();
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    let load = |op: &Op| match *op {
        Op::Load(dst, Operand { place, .. }) => Some((dst, place)),
        _ => None,
    };
    let mut dictionary_reads = 0;
    for body in program.bodies.iter().filter(|body| body.name == "show") {
        for (pc, op) in body.code.iter().enumerate() {
            let Some((dictionary, Place { path: 0, .. })) = load(op) else {
                continue;
            };
            let Some((_, Place { root, path })) = body.code.get(pc + 1).and_then(load) else {
                continue;
            };
            if root != Root::Local(dictionary) || program.paths[path as usize] != [Proj::Field(0)] {
                continue;
            }
            assert_eq!(body.result_ownership[pc], OwnershipClass::Counted);
            for (field_pc, field) in body.code.iter().enumerate().skip(pc + 1) {
                if let Some((_, Place { root, path })) = load(field)
                    && root == Root::Local(dictionary)
                    && path != 0
                {
                    assert_eq!(body.result_ownership[field_pc], OwnershipClass::Counted);
                    dictionary_reads += 1;
                }
            }
        }
    }
    assert!(dictionary_reads >= 2, "an index and a nested dictionary");
    let main = program
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    let mut currents = 0;
    for (pc, op) in main.code.iter().enumerate() {
        if let Op::AddInt(_, current, _)
        | Op::MulInt(_, current, _)
        | Op::AddIntImm(_, current, _)
        | Op::MulIntImm(_, current, _) = *op
        {
            let (load_pc, _) = main.code[..pc]
                .iter()
                .enumerate()
                .rev()
                .find(|(_, earlier)| load(earlier).is_some_and(|(dst, _)| dst == current))
                .expect("the current value is loaded");
            let (_, place) = load(&main.code[load_pc]).unwrap();
            assert!(!program.paths[place.path as usize].is_empty());
            assert_eq!(main.result_ownership[load_pc], OwnershipClass::Counted);
            currents += 1;
        }
    }
    assert_eq!(currents, 2);
}
