pub fn cases() -> Vec<(&'static str, String)> {
    let annotation = format!("{}Int{}", "List<".repeat(255), ">".repeat(255));
    // The enclosing block and Pratt's final chain check each consume budget.
    let value = format!("{}1{}", "[".repeat(253), "]".repeat(253));
    let groups = format!("{}1{}", "(".repeat(253), ")".repeat(253));
    let mut bindings =
        include_str!("../../tests/fixtures/embedded/templates/ordinary_stack/first_binding.wzi")
            .to_string();
    for index in 1..512 {
        bindings.push_str(
            &include_str!(
                "../../tests/fixtures/embedded/templates/ordinary_stack/next_binding.wzi"
            )
            .replace("__INDEX__", &index.to_string())
            .replace("__PREVIOUS__", &(index - 1).to_string()),
        );
    }
    vec![
        (
            "maximal-type-nesting",
            include_str!("../../tests/fixtures/embedded/templates/ordinary_stack/annotation.wzi")
                .replace("__TYPE__", &annotation),
        ),
        (
            "maximal-list-nesting",
            include_str!("../../tests/fixtures/embedded/templates/ordinary_stack/value.wzi")
                .replace("__VALUE__", &value),
        ),
        (
            "maximal-group-nesting",
            include_str!("../../tests/fixtures/embedded/templates/ordinary_stack/value.wzi")
                .replace("__VALUE__", &groups),
        ),
        (
            "inferred-type-node-limit",
            include_str!("../../tests/fixtures/embedded/templates/ordinary_stack/bindings.wzi")
                .replace("__BINDINGS__", &bindings),
        ),
        (
            "native-scalar-loop",
            include_str!("../../tests/fixtures/embedded/programs/vm/native_scalar_loops_resume_and_agree_with_the_vm-01.wzi").to_string(),
        ),
    ]
}
