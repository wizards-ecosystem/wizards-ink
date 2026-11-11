use wizc::syntax;

#[test]
fn witnesses_keep_constructor_and_column_order() {
    let source = include_str!(
        "fixtures/embedded/programs/exhaust_stack/witnesses_keep_constructor_and_column_order-01.wzi"
    );
    let lowered = wizc::lower::lower(source).unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
    let messages: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();

    assert_eq!(
        messages,
        ["this match is missing cases, for example: (false, true)"]
    );
}

fn wide_product_is_checked_on_a_small_host_stack(width: usize) {
    let types = vec!["Bool"; width].join(", ");
    let fields = vec!["_"; width].join(", ");
    let source = format!(
        include_str!(
            "fixtures/embedded/templates/exhaust_stack/a_very_wide_product_is_checked_on_a_small_host_stack-01.wzi"
        ),
        types = types,
        fields = fields,
    );

    let diagnostics = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            let lexed = syntax::lex(&source).unwrap();
            assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
            let parsed = syntax::parse(&source).unwrap();
            assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
            let lowered = wizc::lower::lower(&source).unwrap();
            assert!(lowered.diagnostics.is_empty(), "{:?}", lowered.diagnostics);
            let checked =
                wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0).unwrap();
            checked
                .module_tables()
                .iter()
                .flat_map(|table| table.diagnostics.iter())
                .map(|diagnostic| diagnostic.code.to_string())
                .collect::<Vec<_>>()
        })
        .expect("a thread for the small-stack regression")
        .join()
        .expect("exhaustiveness checking finishes on a 1 MiB host stack");

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_very_wide_product_is_checked_on_a_small_host_stack() {
    wide_product_is_checked_on_a_small_host_stack(2_000);
}

#[test]
#[ignore = "a nightly soak"]
fn a_twenty_thousand_wide_product_is_checked_on_a_small_host_stack() {
    wide_product_is_checked_on_a_small_host_stack(20_000);
}
