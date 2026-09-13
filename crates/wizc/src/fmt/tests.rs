use super::*;

fn fmt(source: &str) -> String {
    format(source).expect("formats cleanly")
}

/// Formatting twice must equal formatting once: the property `wzi fmt` lives on.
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

const EXPLICIT_OPTION_FORMS: &str = include_str!(
    "../../tests/fixtures/embedded/layout-inputs/type-syntax/explicit_option_forms-01.wzi"
);
const CANONICAL_OPTION_FORMS: &str =
    include_str!("../../tests/fixtures/embedded/programs/fmt/canonical_optional_forms-01.wzi");

#[test]
fn canonical_spacing() {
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
        idempotent("import std.fs as fs\nimport std.env as env\nfn f() {\n    let a = 1\n}\n"),
        "import std.fs as fs\nimport std.env as env\n\nfn f() {\n    let a = 1\n}\n"
    );
    // An author's own grouping of imports survives.
    assert_eq!(
        idempotent("import std.fs as fs\n\nimport std.env as env\n"),
        "import std.fs as fs\n\nimport std.env as env\n"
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
    let out = idempotent(source);
    assert!(out.contains("\n        .first_step_here()"), "{out}");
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
fn match_always_breaks() {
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
    let out = idempotent(wide);
    assert!(out.contains("\n    uses fs.read, io\n{\n"), "{out}");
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
fn refuses_broken_input() {
    assert!(format("fn f( {\n").is_err());
}

#[test]
fn corpus_is_already_canonical() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/v0.1");
    let mut checked = 0;
    for entry in std::fs::read_dir(root).expect("example corpus") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "wzi") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read example");
        let formatted =
            format(&source).unwrap_or_else(|d| panic!("{} does not format: {d:?}", path.display()));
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
        idempotent("import std.fs as fs\n\nfn f() uses io, fs.read {\n    let a = 1\n}\n"),
        "import std.fs as fs\n\nfn f() uses fs.read, io {\n    let a = 1\n}\n"
    );
}

#[test]
fn an_effect_row_in_a_type_keeps_its_parentheses() {
    let source = "fn f(g: fn() -> Int uses (fs.read, io)) -> Int {\n    g()\n}\n";
    assert_eq!(idempotent(source), source);
    let single = "fn f(g: fn() -> Int uses io) -> Int {\n    g()\n}\n";
    assert_eq!(idempotent(single), single);
}

/// A signature too long for one line breaks at its parameters.
///
/// It used to break inside the return type instead, leaving the parameters
/// on a 94-column line, and the result did not parse, because the trailing
/// comma the formatter emits was rejected between angle brackets. Both ends
/// of that are fixed: the list breaks in the right place, and a trailing
/// comma is allowed in every comma-separated list Wizzy has.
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
    // No parameters to break, so the type arguments are the only give in the
    // line, and the trailing comma there has to be legal, or the formatter
    // writes a file the parser rejects.
    let out = idempotent(
        "fn nothing_to_break() -> Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>> {\n    Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>>()\n}\n",
    );
    assert!(out.starts_with("fn nothing_to_break() -> Map<\n"), "{out}");
    assert!(out.contains(",\n> {"), "{out}");
}

#[test]
fn the_uses_clause_breaks_without_taking_the_parameters_with_it() {
    let out = idempotent(
        "fn with_effects(path: String, contents: String, mode: Int, retries: Int) uses io, fs.write {\n    print(\"{path}{contents}{mode}{retries}\")\n}\n",
    );
    assert!(
        out.starts_with(
            "fn with_effects(path: String, contents: String, mode: Int, retries: Int)\n    uses fs.write, io\n{\n"
        ),
        "{out}"
    );
}

#[test]
fn a_trailing_comma_between_angle_brackets_is_kept_readable() {
    // What the author wrote collapses to one line when it fits; what matters
    // is that neither spelling is a syntax error.
    assert_eq!(
        idempotent("fn f() -> Result<\n    Float,\n    String,\n> {\n    Ok(1.0)\n}\n"),
        "fn f() -> Result<Float, String> {\n    Ok(1.0)\n}\n"
    );
}

/// A comment means what it is next to, so it stays next to it.
#[test]
fn a_comment_keeps_what_it_describes() {
    // It used to be swept up with the `uses` keyword and re-emitted after the
    // effect row, where the same words describe the effects instead.
    assert_eq!(
        idempotent(
            "fn f(a: Int) -> Int // why this returns Int\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n"
        ),
        "fn f(a: Int) -> Int // why this returns Int\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n"
    );
}

#[test]
fn a_comment_on_its_own_line_stays_before_the_uses_clause() {
    let out = idempotent(
        "fn f(a: Int) -> Int\n    // the effects below are the point\n    uses io\n{\n    print(\"{a}\")\n    a\n}\n",
    );
    assert!(
        out.contains("// the effects below are the point\n    uses io"),
        "{out}"
    );
}

#[test]
fn a_comment_inside_an_effect_row_still_moves_after_it() {
    // The one case that has to move: left where it was, it would comment out
    // the rest of the clause.
    let out = idempotent(
        "fn g(a: Int) -> Int uses io, // an aside\n    fs.read\n{\n    print(\"{a}\")\n    a\n}\n",
    );
    assert!(out.contains("uses fs.read, io // an aside"), "{out}");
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
    // The softline that lets a comment sit inside must not split `()` when
    // there is nothing to sit there.
    assert_eq!(
        idempotent("fn f() -> Int {\n    1\n}\n"),
        "fn f() -> Int {\n    1\n}\n"
    );
    let out = idempotent(
        "fn nothing_to_break() -> Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>> {\n    Map<String, List<Map<String, List<Result<Map<String, Int>, Int>>>>>()\n}\n",
    );
    assert!(out.starts_with("fn nothing_to_break() -> Map<\n"), "{out}");
}

/// A comment in the signature breaks what it is in, not the parameters.
///
/// Making the signature one group so that it breaks at its parameters had a
/// second effect nobody asked for: a comment carries a hard line, a hard line
/// makes the whole group break, and a 22-column parameter list came apart
/// because a comment sat in the return type. When something in the signature
/// must break anyway, the parameters are not the reason and get their own
/// decision back.
#[test]
fn a_comment_does_not_break_the_parameters() {
    let out = idempotent(
        "fn f(x: Int) -> Result<\n    Int, // the value\n    Error,\n> {\n    x\n}\n\nenum Error {\n    Bad\n}\n",
    );
    assert!(out.starts_with("fn f(x: Int) -> Result<\n"), "{out}");
}

#[test]
fn a_comment_after_the_parameter_list_leaves_it_alone() {
    let out = idempotent("fn f(x: Int) // why\n    -> Int\n{\n    x\n}\n");
    assert!(out.starts_with("fn f(x: Int) // why\n"), "{out}");
}

/// A generic parameter list is a comma-separated list like any other.
///
/// It took no trailing comma and no newlines, so the formatter's own output
/// for five type parameters was a file the parser rejected: `fmt --check`
/// caught it, which is the verify pass doing its job and the grammar not
/// doing its part.
#[test]
fn a_long_generic_parameter_list_formats_and_parses() {
    let out = idempotent(
        "fn transform_and_accumulate<Element: Show, Accumulator: Show, Container: Show, Key: Show, Value: Show>(x: Int) -> Int {\n    x\n}\n",
    );
    assert!(
        out.starts_with("fn transform_and_accumulate<\n    Element: Show,\n"),
        "{out}"
    );
    assert!(out.contains(",\n>"), "{out}");
}

/// A `//` comment runs to the end of its line, so nothing may follow it there.
///
/// `trailing_comment` emitted `break_parent`, which breaks enclosing groups but
/// does not end a line, so the separator comma of a list, the next link of a
/// chain, and a binary operator were all written *inside* the comment. The
/// worst of them produced a file that parsed and meant something else; the rest
/// produced files that did not parse. `fmt`'s own verify caught them all and
/// refused the file, which is why these showed up as a formatter that would not
/// format rather than as corrupted source.
#[test]
fn nothing_is_written_after_a_line_comment() {
    // The comma belongs to the element, so it goes before the comment.
    assert_eq!(
        idempotent("fn main() uses io {\n    print(fizzbuzz(i)// c\n)\n}\n"),
        "fn main() uses io {\n    print(\n        fizzbuzz(i), // c\n    )\n}\n"
    );
    // A separator comma is mandatory once a comment has eaten the newline, so
    // losing it made the output unparseable.
    assert_eq!(
        idempotent("fn main() uses io {\n    let xs = [a(1)// c\n, b(2)]\n}\n"),
        "fn main() uses io {\n    let xs = [\n        a(1), // c\n        b(2),\n    ]\n}\n"
    );
    // The next link of a chain.
    assert_eq!(
        idempotent("fn f(s: String) -> Bool {\n    parse(s)// c\n.is_ok()\n}\n"),
        "fn f(s: String) -> Bool {\n    parse(s) // c\n    .is_ok()\n}\n"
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
    let out = idempotent(source);
    assert!(out.contains("\n        ?.bbbbbbbbbbbbbbbbbbbbbb"), "{out}");
}

#[test]
fn trailing_chain_operators_are_canonicalised_to_leading() {
    let source = "fn f(user: A) -> A {\n    some_long_receiver_name?.\n        first_long_optional_field_name?.\n        second_long_optional_field_name.\n        final_long_field_name\n}\n";
    let out = idempotent(source);
    assert!(
        out.contains("\n        ?.first_long_optional_field_name"),
        "{out}"
    );
    assert!(out.contains("\n        .final_long_field_name"), "{out}");
    assert!(!out.contains("?.\n"), "{out}");
}

/// An effect row breaks like every other comma list.
///
/// It was one text node with no break in it, so it simply ran off the line,
/// the only thing the formatter emitted past 90 columns. It is also the one
/// construct a *machine* grows: `wzi fix` maintains it and `wzi merge` resolves
/// a conflict to the union, so rows only ever get wider.
///
/// The first path stays on the `uses` line. spec/01 continues a line that ends
/// with a comma, and `uses` is not one, so a break straight after the keyword
/// ends the clause and the result does not parse.
#[test]
fn a_wide_effect_row_breaks_at_its_commas() {
    let row = (1..=9)
        .map(|n| format!("e{n:02}.read"))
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
    // A row that fits stays on one line, and one that fits only on its own line
    // still gets one.
    assert_eq!(
        idempotent("fn f() uses a, b {\n    print(\"x\")\n}\n"),
        "fn f() uses a, b {\n    print(\"x\")\n}\n"
    );
}

/// Ninety *columns*, not ninety characters.
///
/// Width was counted in Unicode scalar values, so a CJK ideograph and most
/// emoji (two columns each) counted as one, and a combining mark counted as
/// one instead of none. A line of 40 emoji measured 81 and printed at 121; a
/// line of 30 accented letters measured 71 and was broken when the flat form
/// would have fitted in 62.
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
    // The string itself is 82 columns and nothing can break inside one, so the
    // line it sits on is allowed past 90: every other line is not.
    for line in formatted.lines().filter(|l| !l.contains('\u{4e2d}')) {
        assert!(line.width() <= 90, "{} columns: {line:?}", line.width());
    }

    // Narrow where it counts: a combining mark is not a column.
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

/// Three ways of writing a body that takes its own lines, laid out three ways.
///
/// A block and an `if` stayed on the `=>` line; a nested `match` went through
/// the general path, where its hard break always fired, so it dropped to the
/// next line and gained an indent. Nothing a reader could recover from the
/// code, which is what a canonical style is for.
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

/// Two rewrites that are about bytes rather than layout, both reported by
/// `--check` like any other change.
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

/// A hole without a block that requires statement separators stays flat and
/// never grows indentation.
///
/// The expression in a hole is rendered at a width nothing reaches, which stops
/// every *soft* break, but a nested `if` or `match` takes its own lines
/// whatever the width, and a newline is followed by the indentation the next
/// line begins with. Only the newline was replaced, so `else { if` came back as
/// `else {` and five spaces: whitespace the formatter put inside a string.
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
    // It always takes its own lines everywhere else, and a newline is the only
    // separator it has there, so flattening ran two arms together and the
    // result did not parse. `wzi fmt` caught its own output and refused the
    // file, which is how a `match` in a string came to be unformattable.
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
