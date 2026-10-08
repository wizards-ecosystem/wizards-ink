use wizc::{interp, project, vm};

#[test]
fn discarded_block_result_stays_owned_when_an_inner_close_fails() {
    for fail in [false, true] {
        let source = format!(
            r#"
resource Token {{ n: Int }}
fn close(token: Token) uses io {{
 match token {{ Token(n: n) => {{
  print("closed {{n}}")
  if {fail} && n == 1 {{ let _ = 1 / 0 }}
 }} }}
}}
fn main() uses io {{
 let outer = Token(n: 3)
 let _ = {{
  let inner = Token(n: 1)
  Token(n: 2)
 }}
}}
"#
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
    let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn main() uses io {
 var tokens = [Token(n: 1), Token(n: 2)]
 for inout token in &tokens { let _ = 1 / 0 }
}
"#;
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
            r#"
resource Row {{ xs: List<{element}> }}
fn close(row: Row) uses io {{ match row {{ Row(xs: xs) => print("closed {{xs}}") }} }}
fn main() uses io {{
 var row = Row(xs: {values})
 for inout n in &row.xs {{ {body} }}
}}
"#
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
        let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn select(calls: inout Int) -> Int {
 calls += 1
 SELECTED_INDEX
}
fn main() uses io {
 var calls = 0
 var grid = [[Token(n: 1), Token(n: 2)]]
 for inout token in &grid[select(&calls)] {
  token.n += 10
 }
 print("{calls}")
}
"#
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
    let source = r#"
resource Row { xs: List<Int> }
fn close(r: Row) uses io { match r { Row(xs: _) => print("closed") } }
fn consume(r: Row) -> Int uses io {
 close(r)
 0
}
fn main() uses io {
 let direct = Row(xs: [7])
 let first = direct.xs[consume(direct)]
 print("{first}")
 let staged = Row(xs: [7])
 let xs = staged.xs
 let second = xs[consume(staged)]
 print("{second}")
}
"#;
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
    let source = r#"
resource Token { n: Int }
fn close(t: Token) uses io { match t { Token(n: n) => print("closed {n}") } }
fn main() uses io {
 let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
 let selected = items[1..2]
}
"#;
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
    let source = r#"
resource Counter { n: Int }
fn close(c: Counter) uses io { match c { Counter(n: n) => print("closed {n}") } }
fn fail(n: inout Int) { 
 n += 1
 let zero = 0
 let bad = 1 / zero
 }
fn main() uses io { 
 var c = Counter(n: 1)
 fail(&c.n)
 }
"#;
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
