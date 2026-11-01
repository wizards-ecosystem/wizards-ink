mod metering;

use super::*;

const EXPLICIT_OPTION_FORMS: &str = include_str!(
    "../../tests/fixtures/embedded/layout-inputs/type-syntax/explicit_option_forms-01.wzi"
);
const CANONICAL_OPTION_FORMS: &str = include_str!(
    "../../tests/fixtures/embedded/programs/fmt/option_types_use_the_canonical_suffix_without_changing_meaning-01.wzi"
);

fn fmt(source: &str) -> String {
    format(source).expect("formats cleanly")
}

fn idempotent(source: &str) -> String {
    let once = fmt(source);
    let twice = fmt(&once);
    assert_eq!(once, twice, "formatting is not idempotent");
    once
}

#[test]
fn formatter_inputs_and_returned_text_have_exact_owner_limits() {
    let source = "fn main(){}";
    let measured = CompilerRequest::new(CompilerProfile::default());
    let formatted =
        format_file_with_request(&measured, &RootDatabase::default(), "main.wzi", source).unwrap();
    let construction = measured.usage();
    crate::compiler_control::materialize::retire_owned_text(measured.control(), formatted).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 1);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let limits = crate::compiler_control::CompilerLimits {
        operation_source_bytes: complete.operation_source_bytes,
        modules: complete.modules,
        import_edges: complete.import_edges,
        program_targets: complete.program_targets,
        work: complete.work,
        storage: complete.storage,
        diagnostics: complete.diagnostics,
        answer_bytes: complete.answer_bytes,
        ..crate::compiler_control::CompilerLimits::V1
    };
    let exact = CompilerRequest::new(limits.validate().unwrap());
    let formatted =
        format_file_with_request(&exact, &RootDatabase::default(), "main.wzi", source).unwrap();
    assert_eq!(exact.usage(), construction);
    crate::compiler_control::materialize::retire_owned_text(exact.control(), formatted).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: complete.work - 1,
            ..limits
        }
        .validate()
        .unwrap(),
    );
    let formatted =
        format_file_with_request(&one_under, &RootDatabase::default(), "main.wzi", source).unwrap();
    assert_eq!(one_under.usage(), construction);
    let error =
        crate::compiler_control::materialize::retire_owned_text(one_under.control(), formatted)
            .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(matches!(
        one_under.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        format_file_with_request(&cancelled, &RootDatabase::default(), "main.wzi", source,),
        Err(FormatError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(
        cancelled.usage(),
        crate::compiler_control::CompilerUsage::default()
    );
}

#[test]
fn whitespace_formatting_preserves_empty_and_nonempty_owner_boundaries() {
    for (source, retirement_work) in [("", 0), (" \n", 1)] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let formatted =
            format_file_with_request(&request, &RootDatabase::default(), "main.wzi", source)
                .unwrap();
        assert_eq!(formatted, source);
        let construction = request.usage();
        crate::compiler_control::materialize::retire_owned_text(request.control(), formatted)
            .unwrap();
        assert_eq!(request.usage().work, construction.work + retirement_work);
        assert_eq!(request.usage().storage, construction.storage);
        request.try_publish().unwrap();
    }
}

#[test]
fn input_and_output_share_the_source_byte_limit() {
    let source = "fn main(){}";
    let expected = "fn main() {}\n";
    let total = (source.len() + expected.len()) as u64;
    let request = |operation_source_bytes| {
        CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                operation_source_bytes,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let exact = request(total);
    assert_eq!(
        format_with_request(&exact, &RootDatabase::default(), source).unwrap(),
        expected
    );
    exact.try_publish().unwrap();
    let short = request(total - 1);
    assert!(matches!(
        format_with_request(&short, &RootDatabase::default(), source),
        Err(FormatError::Compiler(CompilerError::BudgetExceeded { .. }))
    ));
    assert!(matches!(
        short.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn shared_formatting_keeps_distinct_file_identities_for_identical_bytes() {
    let source = "fn main(){}";
    let expected = "fn main() {}\n";
    let per_file = (source.len() + expected.len()) as u64;
    let request = |operation_source_bytes| {
        CompilerRequest::new(
            crate::compiler_control::CompilerLimits {
                operation_source_bytes,
                ..crate::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let db = RootDatabase::default();
    let exact = request(2 * per_file);
    assert_eq!(
        format_file_with_request(&exact, &db, "first.wzi", source).unwrap(),
        expected
    );
    assert_eq!(exact.control().usage().operation_source_bytes, per_file);
    assert_eq!(
        format_file_with_request(&exact, &db, "first.wzi", expected).unwrap(),
        expected
    );
    assert_eq!(exact.control().usage().operation_source_bytes, per_file);
    assert_eq!(
        format_file_with_request(&exact, &db, "second.wzi", source).unwrap(),
        expected
    );
    assert_eq!(exact.control().usage().operation_source_bytes, 2 * per_file);
    exact.try_publish().unwrap();

    let short = request(2 * per_file - 1);
    assert_eq!(
        format_file_with_request(&short, &db, "first.wzi", source).unwrap(),
        expected
    );
    assert!(matches!(
        format_file_with_request(&short, &db, "second.wzi", source),
        Err(FormatError::Compiler(CompilerError::BudgetExceeded { .. }))
    ));
    assert!(matches!(
        short.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn legal_nesting_formats_on_an_ordinary_stack() {
    std::thread::spawn(|| {
        let sources = [
            format!(
                "fn inspect() {{\nlet value = {}0{}\n}}\n",
                "[".repeat(240),
                "]".repeat(240)
            ),
            format!(
                "fn inspect(value: {}Int{}) {{}}\n",
                "List<".repeat(120),
                ">".repeat(120)
            ),
            format!(
                "fn inspect({}_{}: Int) {{}}\n",
                "Some(".repeat(120),
                ")".repeat(120)
            ),
            format!(
                "fn inspect() {{\n{}0{}\n}}\n",
                "f(".repeat(80),
                ")".repeat(80)
            ),
            format!(
                "fn inspect() {{\n{}0\n{}}}\n",
                "{\n".repeat(100),
                "}\n".repeat(100)
            ),
            format!(
                "fn inspect() {{\n{}0{}\n}}\n",
                "if true { ".repeat(60),
                " } else { 0 }".repeat(60)
            ),
            format!(
                "fn inspect() {{\n{}0{}\n}}\n",
                "fn() { ".repeat(80),
                " }".repeat(80)
            ),
        ];
        for source in sources {
            let once = format(&source).expect("legal nesting formats");
            assert_eq!(format(&once).expect("formatted source formats"), once);
        }
    })
    .join()
    .expect("formatter construction fits the ordinary thread stack");
}

#[test]
fn the_formatter_writes_canonical_spacing() {
    assert_eq!(
        idempotent("fn  main( ) {\nlet x=1+2\n}\n"),
        "fn main() {\n    let x = 1 + 2\n}\n"
    );
    assert_eq!(idempotent("let  X   =  3\n"), "let X = 3\n");
    assert_eq!(
        idempotent("fn f(a:Int,b:inout List<Int>,c:Int=3)->Int {\na\n}\n"),
        "fn f(a: Int, b: inout List<Int>, c: Int = 3) -> Int {\n    a\n}\n"
    );
}

#[test]
fn deterministic_scope_keeps_its_one_spelling() {
    assert_eq!(
        idempotent("fn f(){\nscope   deterministic{\n}\n}\n"),
        "fn f() {\n    scope deterministic {}\n}\n"
    );
}

#[test]
fn parameter_patterns_round_trip() {
    assert_eq!(
        idempotent("fn f((x,y):(Int,Int),Pair(left:a,right:_):Pair) {\nx\n}\n"),
        "fn f((x, y): (Int, Int), Pair(left: a, right: _): Pair) {\n    x\n}\n"
    );
}

#[test]
fn option_types_use_the_canonical_suffix_without_changing_meaning() {
    assert_eq!(idempotent(EXPLICIT_OPTION_FORMS), CANONICAL_OPTION_FORMS);
}

#[test]
fn blank_lines_collapse_to_one() {
    assert_eq!(
        idempotent("fn f() {\n    let a = 1\n\n\n\n    let b = 2\n}\n"),
        "fn f() {\n    let a = 1\n\n    let b = 2\n}\n"
    );
}

#[test]
fn items_are_separated_by_one_blank_line() {
    assert_eq!(
        idempotent("import std.fs\nimport std.env\nfn f() {\n    let a = 1\n}\n"),
        "import std.fs\nimport std.env\n\nfn f() {\n    let a = 1\n}\n"
    );
    assert_eq!(
        idempotent("import std.fs\n\nimport std.env\n"),
        "import std.fs\n\nimport std.env\n"
    );
}

#[test]
fn import_alias_spacing_comments_and_line_endings_are_canonical() {
    assert_eq!(
        format("import  std . fs  as  files // keep\r\n").expect("formats"),
        "import std.fs as files // keep\n"
    );
}

#[test]
fn comments_survive_in_place() {
    let source = "// leading\nfn f() {\n    // inside\n    let a = 1 // trailing\n}\n";
    assert_eq!(idempotent(source), source);
}

#[test]
fn doc_comments_stay_attached() {
    let source = "/// Loads names.\nfn load() {\n    let a = 1\n}\n";
    assert_eq!(idempotent(source), source);
}

#[test]
fn long_calls_break_one_argument_per_line() {
    let source = "fn f() {\n    let p = some_function_with_a_long_name(alpha_value, beta_value, gamma_value, delta_value)\n}\n";
    assert_eq!(
        idempotent(source),
        "fn f() {\n    let p = some_function_with_a_long_name(\n        alpha_value,\n        beta_value,\n        gamma_value,\n        delta_value,\n    )\n}\n"
    );
}

#[test]
fn long_chains_break_leading_dot() {
    let source = "fn f() {\n    let x = some_long_receiver_name.first_step_here().second_step_here().third_step_here().fourth_step_here()\n}\n";
    let formatted = idempotent(source);
    assert!(
        formatted.contains("\n        .first_step_here()"),
        "{formatted}"
    );
}

#[test]
fn structs_and_enums_use_newline_separated_members() {
    assert_eq!(
        idempotent("struct Point { x: Float, y: Float }\n"),
        "struct Point {\n    x: Float\n    y: Float\n}\n"
    );
    assert_eq!(
        idempotent("enum Shape { Circle(Float), Rect(Float,Float), Empty }\n"),
        "enum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\n"
    );
}

#[test]
fn a_match_always_breaks_across_lines() {
    assert_eq!(
        idempotent("fn f(n: Int) -> String {\n    match n { 0 => \"z\", _ => \"o\" }\n}\n"),
        "fn f(n: Int) -> String {\n    match n {\n        0 => \"z\"\n        _ => \"o\"\n    }\n}\n"
    );
}

#[test]
fn statement_ifs_break_but_expression_ifs_may_not() {
    assert_eq!(
        idempotent("fn f(x: Int) {\n    if x > 0 { print(\"hi\") }\n}\n"),
        "fn f(x: Int) {\n    if x > 0 {\n        print(\"hi\")\n    }\n}\n"
    );
    assert_eq!(
        idempotent("fn f(x: Int) -> Int {\n    if x > 0 { 1 } else { 2 }\n}\n"),
        "fn f(x: Int) -> Int {\n    if x > 0 { 1 } else { 2 }\n}\n"
    );
}

#[test]
fn jumps_format_as_expressions() {
    let source = "fn f(o: Int?) -> Result<Int, String> {\n    let n = o ?? return Err(\"none\")\n    Ok(n)\n}\n";
    assert_eq!(idempotent(source), source);
}

#[test]
fn uses_clause_breaks_only_when_the_header_is_too_wide() {
    assert_eq!(
        idempotent("fn main()uses io{\nlet a = 1\n}\n"),
        "fn main() uses io {\n    let a = 1\n}\n"
    );
    let wide = "fn a_function_with_quite_a_long_name(path: String) -> Result<List<String>, fs.Error> uses fs.read, io {\n    let a = 1\n}\n";
    let formatted = idempotent(wide);
    assert!(
        formatted.contains("\n    uses fs.read, io\n{\n"),
        "{formatted}"
    );
}

#[test]
fn strings_keep_their_holes_and_escapes() {
    let source = "fn f() {\n    print(\"a {b:.2} {{lit}} {c.d()}\")\n}\n";
    assert_eq!(idempotent(source), source);
}

#[test]
fn empty_collection_constructors_and_contextual_lists() {
    let source = "fn f() {\n    var a = Map<String, Int>()\n    var b: List<Int> = []\n    var c = List<Int>()\n}\n";
    assert_eq!(idempotent(source), source);
}

#[test]
fn explicit_type_application_formats_as_one_call_suffix() {
    assert_eq!(
        idempotent(
            "fn f() {\n    let value=choose < List < Int > , Map < String , Int > > ([])\n}\n"
        ),
        "fn f() {\n    let value = choose<List<Int>, Map<String, Int>>([])\n}\n"
    );
}

#[test]
fn the_formatter_refuses_broken_input() {
    assert!(format("fn f( {\n").is_err());
}

#[test]
fn corpus_is_already_canonical() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/v0.1");
    let mut checked = 0;
    for entry in std::fs::read_dir(root).expect("example corpus") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|extension| extension != "wzi") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read example");
        let formatted = format(&source)
            .unwrap_or_else(|error| panic!("{} does not format: {error:?}", path.display()));
        assert_eq!(
            formatted,
            source,
            "{} is not in canonical form",
            path.display()
        );
        assert_eq!(
            format(&formatted).expect("reformats"),
            formatted,
            "{} formatting is not idempotent",
            path.display()
        );
        checked += 1;
    }
    assert!(checked >= 13, "expected the whole corpus, saw {checked}");
}

#[test]
fn effect_declarations_and_rows_format() {
    assert_eq!(idempotent("pub  effect  ai\n"), "pub effect ai\n");
    assert_eq!(idempotent("effect fs . read\n"), "effect fs.read\n");
}

#[test]
fn uses_clauses_are_sorted() {
    assert_eq!(
        idempotent("import std.fs\n\nfn f() uses io, fs.read {\n    let a = 1\n}\n"),
        "import std.fs\n\nfn f() uses fs.read, io {\n    let a = 1\n}\n"
    );
}

#[test]
fn an_effect_row_in_a_type_keeps_its_parentheses() {
    let source = "fn f(g: fn() -> Int uses (fs.read, io)) -> Int {\n    g()\n}\n";
    assert_eq!(idempotent(source), source);
    let single = "fn f(g: fn() -> Int uses io) -> Int {\n    g()\n}\n";
    assert_eq!(idempotent(single), single);
}

#[test]
fn a_signature_breaks_at_its_parameters() {
    assert_eq!(
        idempotent(
            "fn parse_atom(ts: List<Int>, i: inout Int, env: Map<String, Float>) -> Result<Float, String> {\n    Ok(1.0)\n}\n"
        ),
        "fn parse_atom(\n    ts: List<Int>,\n    i: inout Int,\n    env: Map<String, Float>,\n) -> Result<Float, String> {\n    Ok(1.0)\n}\n"
    );
}

#[test]
fn a_signature_that_fits_stays_on_one_line() {
    assert_eq!(
        idempotent("fn f(a: Int, b: Int) -> Result<Int, String> {\n    Ok(a + b)\n}\n"),
        "fn f(a: Int, b: Int) -> Result<Int, String> {\n    Ok(a + b)\n}\n"
    );
}

#[test]
fn a_return_type_breaks_only_when_nothing_else_can() {
    // With no parameters to break, the type arguments do, so their trailing comma must parse.
    let formatted = idempotent(
        "fn nothing_to_break() -> Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>> {\n    Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>>()\n}\n",
    );
    assert!(
        formatted.starts_with("fn nothing_to_break() -> Map<\n"),
        "{formatted}"
    );
    assert!(formatted.contains(",\n> {"), "{formatted}");
}

#[test]
fn the_uses_clause_breaks_without_taking_the_parameters_with_it() {
    let formatted = idempotent(
        "fn with_effects(path: String, contents: String, mode: Int, retries: Int) uses io, fs.write {\n    print(\"{path}{contents}{mode}{retries}\")\n}\n",
    );
    assert!(
        formatted.starts_with(
            "fn with_effects(path: String, contents: String, mode: Int, retries: Int)\n    uses fs.write, io\n{\n"
        ),
        "{formatted}"
    );
}

#[test]
fn a_trailing_comma_between_angle_brackets_is_kept_readable() {
    assert_eq!(
        idempotent("fn f() -> Result<\n    Float,\n    String,\n> {\n    Ok(1.0)\n}\n"),
        "fn f() -> Result<Float, String> {\n    Ok(1.0)\n}\n"
    );
}

#[test]
fn a_comment_keeps_what_it_describes() {
    assert_eq!(
        idempotent(
            "fn f(a: Int) -> Int // why this returns Int\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n"
        ),
        "fn f(a: Int) -> Int // why this returns Int\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n"
    );
}

#[test]
fn a_comment_on_its_own_line_stays_before_the_uses_clause() {
    let formatted = idempotent(
        "fn f(a: Int) -> Int\n    // the effects below are the point\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n",
    );
    assert!(
        formatted.contains("// the effects below are the point\n    uses io"),
        "{formatted}"
    );
}

#[test]
fn a_comment_inside_an_effect_row_still_moves_after_it() {
    // Left in place, this comment would swallow the rest of the clause.
    let formatted = idempotent(
        "fn g(a: Int) -> Int uses io, // an aside\n    fs.read\n{\n    print(\"{a}\")\n    a\n}\n",
    );
    assert!(
        formatted.contains("uses fs.read, io // an aside"),
        "{formatted}"
    );
}

#[test]
fn a_comment_between_brackets_is_indented_between_them() {
    assert_eq!(
        idempotent("fn g() -> Int {\n    let c = (\n// just a comment\n)\n    1\n}\n"),
        "fn g() -> Int {\n    let c = (\n        // just a comment\n    )\n    1\n}\n"
    );
    assert_eq!(
        idempotent("fn g() -> List<Int> {\n    [\n// nothing yet\n]\n}\n"),
        "fn g() -> List<Int> {\n    [\n        // nothing yet\n    ]\n}\n"
    );
}

#[test]
fn empty_brackets_with_nothing_in_them_stay_together() {
    assert_eq!(
        idempotent("fn f() -> Int {\n    1\n}\n"),
        "fn f() -> Int {\n    1\n}\n"
    );
    let formatted = idempotent(
        "fn nothing_to_break() -> Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>> {\n    Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>>()\n}\n",
    );
    assert!(
        formatted.starts_with("fn nothing_to_break() -> Map<\n"),
        "{formatted}"
    );
}

#[test]
fn a_comment_does_not_break_the_parameters() {
    let formatted = idempotent(
        "fn f(x: Int) -> Result<\n    Int, // the value\n    Error,\n> {\n    x\n}\n\nenum Error {\n    Bad\n}\n",
    );
    assert!(
        formatted.starts_with("fn f(x: Int) -> Result<\n"),
        "{formatted}"
    );
}

#[test]
fn a_comment_after_the_parameter_list_leaves_it_alone() {
    let formatted = idempotent("fn f(x: Int) // why\n    -> Int\n{\n    x\n}\n");
    assert!(
        formatted.starts_with("fn f(x: Int) // why\n"),
        "{formatted}"
    );
}

#[test]
fn a_long_generic_parameter_list_formats_and_parses() {
    let formatted = idempotent(
        "fn transform_and_accumulate<Element: Show, Accumulator: Show, Container: Show, Key: Show, Value: Show>(x: Int) -> Int {\n    x\n}\n",
    );
    assert!(
        formatted.starts_with("fn transform_and_accumulate<\n    Element: Show,\n"),
        "{formatted}"
    );
    assert!(formatted.contains(",\n>"), "{formatted}");
}

#[test]
fn nothing_is_written_after_a_line_comment() {
    assert_eq!(
        idempotent("fn main() uses io {\n    print(fizzbuzz(i)// c\n)\n}\n"),
        "fn main() uses io {\n    print(\n        fizzbuzz(i), // c\n    )\n}\n"
    );
    assert_eq!(
        idempotent("fn main() uses io {\n    let xs = [a(1)// c\n, b(2)]\n}\n"),
        "fn main() uses io {\n    let xs = [\n        a(1), // c\n        b(2),\n    ]\n}\n"
    );
    assert_eq!(
        idempotent("fn f(s: String) -> Bool {\n    parse(s)// c\n.is_ok()\n}\n"),
        "fn f(s: String) -> Bool {\n    parse(s) // c\n        .is_ok()\n}\n"
    );
}

#[test]
fn an_optional_chain_breaks_with_leading_question_dots() {
    let source = "\
struct A {
    bbbbbbbbbbbbbbbbbbbbbb: Option<A>
}

fn f(u: A) -> Option<A> {
    u.bbbbbbbbbbbbbbbbbbbbbb?.bbbbbbbbbbbbbbbbbbbbbb?.bbbbbbbbbbbbbbbbbbbbbb?.bbbbbbbbbbbbbbbbbbbbbb
}
";
    let formatted = idempotent(source);
    assert!(
        formatted.contains("\n        ?.bbbbbbbbbbbbbbbbbbbbbb"),
        "{formatted}"
    );
}

#[test]
fn trailing_chain_operators_are_canonicalised_to_leading() {
    let source = "fn f(user: A) -> A {\n    some_long_receiver_name?.\n        first_long_optional_field_name?.\n        second_long_optional_field_name.\n        final_long_field_name\n}\n";
    let formatted = idempotent(source);
    assert!(
        formatted.contains("\n        ?.first_long_optional_field_name"),
        "{formatted}"
    );
    assert!(
        formatted.contains("\n        .final_long_field_name"),
        "{formatted}"
    );
    assert!(!formatted.contains("?.\n"), "{formatted}");
}

#[test]
fn a_wide_effect_row_breaks_at_its_commas() {
    let row = (1..=9)
        .map(|count| format!("e{count:02}.read"))
        .collect::<Vec<_>>()
        .join(", ");
    let formatted = idempotent(&format!(
        "fn everything() uses {row} {{\n    print(\"x\")\n}}\n"
    ));
    assert_eq!(
        formatted,
        "fn everything()\n    uses e01.read,\n        e02.read,\n        e03.read,\n        e04.read,\n        e05.read,\n        e06.read,\n        e07.read,\n        e08.read,\n        e09.read\n{\n    print(\"x\")\n}\n"
    );
    for line in formatted.lines() {
        assert!(line.chars().count() <= 90, "{line:?}");
    }
    assert_eq!(
        idempotent("fn f() uses a, b {\n    print(\"x\")\n}\n"),
        "fn f() uses a, b {\n    print(\"x\")\n}\n"
    );
}

#[test]
fn a_column_is_a_column() {
    use unicode_width::UnicodeWidthStr;

    let wide = format!(
        "fn main() uses io {{\n    print(\"{}\", aaaaaaaaaa, bbbbbbbbbb, cc)\n}}\n",
        "\u{4e2d}".repeat(40)
    );
    let formatted = idempotent(&wide);
    assert!(
        formatted.lines().count() > 3,
        "121 columns went out flat:\n{formatted}"
    );
    // The 82-column string cannot break, so only its own line may pass 90.
    for line in formatted.lines().filter(|line| !line.contains('\u{4e2d}')) {
        assert!(line.width() <= 90, "{} columns: {line:?}", line.width());
    }

    let narrow = format!(
        "fn main() uses io {{\n    print(\"{}\", aa)\n}}\n",
        "e\u{301}".repeat(30)
    );
    let formatted = idempotent(&narrow);
    assert_eq!(
        formatted.lines().count(),
        3,
        "62 columns was broken up:\n{formatted}"
    );
}

#[test]
fn every_match_arm_body_starts_on_the_arrow_line() {
    let source = "\
fn f(x: Int, u: Int) -> Int {
    match x {
        0 => match u {
            1 => 2
            _ => 3
        }
        1 => if u > 0 { 1 } else { 2 }
        2 => {
            let z = u
            z
        }
        _ => 0
    }
}
";
    assert_eq!(idempotent(source), source);
}

#[test]
fn a_byte_order_mark_and_crlf_are_canonicalised() {
    assert_eq!(
        fmt("\u{feff}fn f() -> Int {\n    1\n}\n"),
        "fn f() -> Int {\n    1\n}\n",
        "the mark survived"
    );
    assert_eq!(
        fmt("fn f() -> Int {\r\n    1\r\n}\r\n"),
        "fn f() -> Int {\n    1\n}\n"
    );
}

#[test]
fn a_hole_is_flattened_including_its_indentation() {
    let source = "fn f(a: Bool, b: Bool) -> String {\n    \"{if a { 1 } else { if b { 2 } else { 3 } }}\"\n}\n";
    let formatted = idempotent(source);
    assert!(
        formatted.contains("else { if b { 2 } else { 3 } }"),
        "indentation leaked into the hole:\n{formatted}"
    );
    assert_eq!(formatted, source);

    // A `match` in a hole keeps the commas Wizzy also accepts between arms.
    let with_match = "fn f(n: Int) -> String {\n    \"{match n { 0 => 1, _ => 2 }}\"\n}\n";
    assert_eq!(idempotent(with_match), with_match);
}

#[test]
fn a_hole_keeps_the_newlines_a_block_needs_between_statements() {
    let source = "fn f(callback: fn(Int) -> Int) -> String {\n    \"{callback(fn(value) {\n        let copy = value\n        copy + 1\n    })}\"\n}\n";
    let formatted = idempotent(source);
    assert_eq!(
        formatted,
        "fn f(callback: fn(Int) -> Int) -> String {\n    \"{callback(\n        fn(value) {\n            let copy = value\n            copy + 1\n        },\n    )}\"\n}\n"
    );
}

#[test]
fn a_commented_hole_writes_its_line_endings_as_lf() {
    let canonical = "fn main() {\n    let s = \"a{ // c\n    1}\"\n}\n";
    for ending in ["\n", "\r\n", "\r"] {
        assert_eq!(idempotent(&canonical.replace('\n', ending)), canonical);
    }
}

#[test]
fn a_comment_in_a_type_row_stays_inside_its_parentheses() {
    assert_eq!(
        idempotent("fn main() {\n    let f: fn() uses (a, // c\n        b) = g\n}\n"),
        "fn main() {\n    let f: fn() uses (\n        a,\n        b // c\n    ) = g\n}\n"
    );
    assert_eq!(
        idempotent("fn main() {\n    let f: fn() uses ( // c\n    // d\n    ) = g\n}\n"),
        "fn main() {\n    let f: fn() uses (\n        // c\n        // d\n    ) = g\n}\n"
    );
    assert_eq!(
        idempotent("fn f(g: fn() uses (a, b // c\n), h: Int) {\n}\n"),
        "fn f(\n    g: fn() uses (\n        a,\n        b // c\n    ),\n    h: Int,\n) {}\n"
    );
}

#[test]
fn a_comment_after_a_clause_that_ends_on_one_keeps_its_own_line() {
    assert_eq!(
        idempotent("fn f() uses io, // a\n    fs.read // b\n{\n    let x = 1\n}\n"),
        "fn f()\n    uses fs.read, io // a\n// b\n{\n    let x = 1\n}\n"
    );
    assert_eq!(
        idempotent("fn f() uses io, // a\n    // b\n    fs.read {\n    let x = 1\n}\n"),
        "fn f()\n    uses fs.read, io // a\n// b\n{\n    let x = 1\n}\n"
    );
    assert_eq!(
        idempotent("interface I {\n    fn f() uses a, // x\n    // y\n    b\n    fn g()\n}\n"),
        "interface I {\n    fn f()\n        uses a, b // x\n    // y\n    fn g()\n}\n"
    );
}

#[test]
fn a_comment_ending_a_chain_link_adds_no_blank_line() {
    let commented = "fn f() {\n    let x = y\n        .first() // one\n        .second()\n        .third()\n}\n";
    assert_eq!(idempotent(commented), commented);
    let blank = "fn f() {\n    let x = y\n        .first() // one\n\n        // two\n        .second()\n        .third()\n}\n";
    assert_eq!(idempotent(blank), blank);
    assert_eq!(
        idempotent("fn f() {\n    assert y[0]. // one\n    second()\n}\n"),
        "fn f() {\n    assert y[0] // one\n        .second()\n}\n"
    );
}

#[test]
fn a_comment_on_a_short_receiver_keeps_its_space() {
    for receiver in ["x", "user", "abcde"] {
        let source = format!("fn f() {{\n    {receiver} // c\n        .describe()\n}}\n");
        assert_eq!(idempotent(&source), source);
    }
}

#[test]
fn a_commented_hole_is_measured_line_by_line() {
    let fits = format!(
        "fn main() {{\n    g(\"{}{{ // c\n    1}}\", {})\n}}\n",
        "a".repeat(40),
        "b".repeat(60)
    );
    assert_eq!(idempotent(&fits), fits);
    let first_line_too_wide = format!(
        "fn main() {{\n    g(\"{}{{ // c\n    1}}\", b)\n}}\n",
        "a".repeat(90)
    );
    assert_eq!(
        idempotent(&first_line_too_wide),
        format!(
            "fn main() {{\n    g(\n        \"{}{{ // c\n    1}}\",\n        b,\n    )\n}}\n",
            "a".repeat(90)
        )
    );
}
