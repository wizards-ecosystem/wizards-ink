use wizc::syntax::{lexer, parser};

#[test]
fn witnesses_keep_constructor_and_column_order() {
    let source = include_str!(
        "fixtures/embedded/programs/exhaust_stack/witnesses_keep_constructor_and_column_order-01.wzi"
    );
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
    let messages: Vec<&str> = checked
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter())
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();

    assert_eq!(
        messages,
        ["this match is missing cases — for example: (false, true)"]
    );
}

#[test]
fn a_very_wide_product_is_checked_on_a_small_host_stack() {
    const WIDTH: usize = 20_000;

    let types = vec!["Bool"; WIDTH].join(", ");
    let fields = vec!["_"; WIDTH].join(", ");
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
            let lexed = lexer::lex(&source);
            assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
            let parsed = parser::parse(&source, &lexed);
            assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
            let lowered = wizc::lower::lower(&source, &lexed, &parsed.tree);
            assert!(lowered.diagnostics.is_empty(), "{:?}", lowered.diagnostics);
            let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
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
