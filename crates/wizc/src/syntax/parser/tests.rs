use super::*;

use crate::syntax::kind::NodeKind::*;
use crate::syntax::tree::NodeId;

fn lex(source: &str) -> Lexed {
    crate::syntax::lex(source)
        .expect("lexer test admitted")
        .as_ref()
        .clone()
}

fn parse(source: &str, _lexed: &Lexed) -> Parsed {
    crate::syntax::parse(source)
        .expect("parser test admitted")
        .as_ref()
        .clone()
}

fn parse_ok(source: &str) -> Parsed {
    let lexed = lex(source);
    assert_eq!(lexed.diagnostics, vec![], "lex errors for {source:?}");
    let parsed = parse(source, &lexed);
    assert_eq!(parsed.diagnostics, vec![], "parse errors for {source:?}");
    assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
    parsed
}

fn reconstructs(source: &str) {
    let lexed = lex(source);
    let parsed = parse(source, &lexed);
    assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
}

fn parse_codes(source: &str) -> Vec<&'static str> {
    let lexed = lex(source);
    parse(source, &lexed)
        .diagnostics
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn a_token_nobody_can_read_still_holds_its_place() {
    reconstructs("fn main() {\n    let xs = [1, @, 3]\n}\n");
    reconstructs("fn f(a: Int, b: Int) {\n}\n\nfn main() {\n    f(1, @)\n}\n");
    assert_eq!(
        parse_codes("fn main() {\n    let xs = [1, @, 3]\n}\n"),
        Vec::<&str>::new(),
        "the lexer reports the character; the parser does not report it again"
    );
}

#[test]
fn bit_operators_parse_beside_generic_closers_and_inout_markers() {
    parse_ok("fn f(n: Int) -> Int {\n    n >> 2\n}\n");
    parse_ok("fn f(n: Int) -> Int {\n    n << 2 | n & 1 ^ ~n\n}\n");
    parse_ok("fn f(xs: List<List<Int>>) -> List<List<Int>> {\n    xs\n}\n");
    parse_ok("fn f(xs: Map<Int, List<Set<Int>>>) -> Int {\n    g<List<List<Int>>>(xs) >> 1\n}\n");
    parse_ok("fn f(xs: List<Int>) {\n    sort(&xs)\n    let b = g(xs.len() & 1)\n}\n");
    parse_ok(
        "fn f(n: Int) -> Bool {\n    match n {\n        1 | 2 => n & 1 == 1\n        _ => false\n    }\n}\n",
    );
    parse_ok("fn f(n: Int) -> Int {\n    n\n        << 2\n        | 1\n}\n");
    assert_eq!(
        parse_codes("fn f(n: Int) -> Bool {\n    n > >2\n}\n").first(),
        Some(&"expected-expression")
    );
    assert_eq!(
        parse_codes("fn f(n: Int) -> Int {\n    ~ n\n}\n"),
        ["prefix-spacing"]
    );
}

#[test]
fn shut_words_teach_the_language_mechanism() {
    assert_eq!(
        parse_codes("fn f<T>(x: T) {\n    defer x\n}\n"),
        vec!["no-defer"]
    );
    assert_eq!(
        parse_codes("struct Query {\n    where: Int\n}\n"),
        vec!["no-where-clause"]
    );
    assert_eq!(
        parse_codes("trait Visible {\n}\nimpl Visible {\n}\nunsafe"),
        vec!["no-user-traits", "no-user-traits", "no-unsafe"]
    );
}

#[test]
fn the_closed_syntax_teaches_its_replacement() {
    fn refused(source: &str) -> Diagnostic {
        let lexed = lex(source);
        assert_eq!(lexed.diagnostics, vec![], "{source:?}");
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "{source:?}: {:?}",
            parsed.diagnostics
        );
        parsed.diagnostics[0].clone()
    }
    let fixed = |source: &str, applicability: Applicability| {
        let diagnostic = refused(source);
        assert_eq!(diagnostic.code, "no-word-operators", "{source:?}");
        let fixit = &diagnostic.fixits[0];
        assert_eq!(fixit.applicability, applicability, "{source:?}");
        crate::diagnostics::apply(source, &fixit.edits)
            .expect("edit application succeeds")
            .expect("the edit applies")
    };
    assert_eq!(
        fixed(
            "fn f(a: Bool, b: Bool) -> Bool {\n    a and b\n}\n",
            Applicability::MachineApplicable
        ),
        "fn f(a: Bool, b: Bool) -> Bool {\n    a && b\n}\n"
    );
    assert_eq!(
        fixed(
            "fn f(a: Bool, b: Bool) -> Bool {\n    a or\n        b\n}\n",
            Applicability::MachineApplicable
        ),
        "fn f(a: Bool, b: Bool) -> Bool {\n    a ||\n        b\n}\n"
    );
    assert_eq!(
        fixed(
            "fn f(a: Bool) -> Bool {\n    not a\n}\n",
            Applicability::MaybeIncorrect
        ),
        "fn f(a: Bool) -> Bool {\n    !a\n}\n"
    );
    assert_eq!(
        refused("fn f(a: Bool) -> Bool {\n    a and b\n}\n").message,
        "Wizzy writes `and` as `&&`: the boolean operators are `&&`, `||` and `!`"
    );
    for (word, punctuation) in [("and", "&&"), ("or", "||")] {
        let source = format!("fn f(a: Bool, b: Bool) -> Bool {{\n    a\n        {word} b\n}}\n");
        let rewritten = fixed(&source, Applicability::MachineApplicable);
        assert_eq!(rewritten, source.replace(word, punctuation));
        parse_ok(&rewritten);
    }
    parse_ok("fn f(and: Int, or: Int) -> Int {\n    let not = and + or\n    not(not)\n}\n");

    for (source, code, message) in [
        (
            "fn f() {\n    loop {\n        break 1\n    }\n}\n",
            "no-loop-values",
            "`break` carries no value: a loop is a statement, so assign a `var` declared before the loop, or `return` the value from a function that holds the loop",
        ),
        (
            "fn f() {\n    loop {\n        continue 1\n    }\n}\n",
            "no-loop-values",
            "`continue` carries no value: it starts the next pass of the nearest loop",
        ),
        (
            "fn f() {\n    let x = while true {\n    }\n}\n",
            "no-loop-values",
            "a loop is a statement and has no value: assign a `var` declared before the loop, or `return` the value from a function that holds the loop",
        ),
        (
            "import std.fs.*\n",
            "no-glob-imports",
            "Wizzy has no glob imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`",
        ),
        (
            "import std.fs.{read_text, write_text}\n",
            "no-glob-imports",
            "Wizzy has no selective imports: import the module and qualify what it declares, `import std.fs` and then `fs.read_text(path)`",
        ),
        (
            "fn *(a: Int, b: Int) -> Int {\n    a\n}\n",
            "no-operator-overloading",
            "Wizzy has no operator overloading: operators are built in and never run user code, so name the function, `fn plus(a: Vector, b: Vector)`, and call it as `a.plus(b)`",
        ),
        (
            "fn f(p: *const Int) {\n}\n",
            "no-pointers",
            "Wizzy has no pointer types: a parameter the function changes is written `name: inout T`, and foreign memory stays behind a component boundary or a generated native binding (ADR-0128)",
        ),
        (
            "fn f(p: &mut Int) {\n}\n",
            "no-pointers",
            "Wizzy has no reference types: a parameter the function changes is written `name: inout T`, and every other value is passed as itself",
        ),
        (
            "fn f(p: Int) -> Int {\n    *p\n}\n",
            "no-pointers",
            "Wizzy has no pointers to dereference: a name holds its value, and a function that changes its caller's value takes it `inout`",
        ),
    ] {
        let diagnostic = refused(source);
        assert_eq!(
            (diagnostic.code, diagnostic.message.as_str()),
            (code, message),
            "{source:?}"
        );
    }

    let glob = refused("import std.fs.*\n");
    let repaired = crate::diagnostics::apply("import std.fs.*\n", &glob.fixits[0].edits)
        .expect("edit application succeeds")
        .expect("the edit applies");
    assert_eq!(repaired, "import std.fs\n");
    assert_eq!(parse_codes("fn <T>(x: T) {\n}\n"), vec!["expected"]);
}

#[test]
fn pub_before_an_import_or_a_test_is_one_mistake() {
    for source in ["pub import x\n", "pub test \"x\" {\n}\n"] {
        let lexed = lex(source);
        let codes: Vec<_> = parse(source, &lexed)
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        assert_eq!(codes, ["expected-item"], "{source}");
    }
}

#[test]
fn a_refused_construct_after_pub_is_named_for_its_own_word() {
    for (source, code, word) in [
        (
            "pub trait Foo {}\nfn main() {}\n",
            "no-user-traits",
            "trait",
        ),
        ("pub impl Foo {}\nfn main() {}\n", "no-user-traits", "impl"),
        ("pub do {}\nfn main() {}\n", "no-do-while", "`do"),
        (
            "pub query fn f() {}\nfn main() {}\n",
            "reserved-word",
            "`query`",
        ),
    ] {
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
        let [diagnostic] = parsed.diagnostics.as_slice() else {
            panic!("{source:?}: {:?}", parsed.diagnostics);
        };
        assert_eq!(diagnostic.code, code, "{source:?}");
        assert!(diagnostic.message.contains(word), "{}", diagnostic.message);
        assert_eq!(diagnostic.span.start, 4, "{source:?}");
    }
}

#[test]
fn a_keyless_map_skips_a_balanced_brace_and_stops_at_the_enclosing_one() {
    for opener in ["(", "["] {
        let source = format!(
            "fn main() {{\n    let x = [: {opener}1\n    let y = 2\n}}\n\nfn other() {{\n    let z = 3\n}}\n"
        );
        assert_eq!(
            parse_codes(&source),
            vec!["map-entry-needs-a-key", "expected"],
            "{source:?}"
        );
    }
    assert_eq!(
        parse_codes("fn main() {\n    let x = [: {1}]\n    let y = 2\n}\n\nfn other() {\n}\n"),
        vec!["map-entry-needs-a-key"]
    );
    assert_eq!(
        parse_codes("fn main() {\n    let x = [: 1 }\n\nfn other() {\n}\n"),
        vec!["map-entry-needs-a-key", "expected"]
    );
}

#[test]
fn an_else_on_its_own_line_is_only_joined_when_no_comment_lies_between() {
    let fixes = |source: &str| {
        let parsed = parse(source, &lex(source));
        let [diagnostic] = parsed.diagnostics.as_slice() else {
            panic!("{source:?}: {:?}", parsed.diagnostics);
        };
        assert_eq!(diagnostic.code, "else-on-its-own-line");
        diagnostic.fixits.len()
    };
    assert_eq!(
        fixes("fn f() {\n    if a {\n    }\n\n    else {\n    }\n}\n"),
        1
    );
    assert_eq!(
        fixes("fn f() {\n    if a {\n    } // note\n    else {\n    }\n}\n"),
        0
    );
    assert_eq!(
        fixes("fn f() {\n    if a {\n    }\n    // own\n    else {\n    }\n}\n"),
        0
    );
}

#[test]
fn opaque_in_a_name_position_is_an_ordinary_keyword_name_error() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_is_a_keyword_not_a_name-01.wzi"
    );
    let lexed = lex(source);
    let parsed = parse(source, &lexed);
    assert!(!parsed.diagnostics.is_empty());
    assert!(
        parsed
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == "keyword-name"),
        "{:?}",
        parsed.diagnostics
    );
    assert!(parsed.diagnostics.iter().all(|diagnostic| {
        diagnostic.message == "`opaque` is a keyword and cannot be used as a name"
    }));
    assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
}

#[test]
fn nesting_is_bounded_and_the_file_survives_it() {
    let deep = format!(
        "fn main() {{\n    let xs = {}1{}\n}}\n\nfn later() {{\n}}\n",
        "[".repeat(300),
        "]".repeat(300)
    );
    assert_eq!(parse_codes(&deep), vec!["nesting-limit"]);
    reconstructs(&deep);
}

#[test]
fn nested_grammar_uses_the_default_thread_stack() {
    std::thread::spawn(|| {
        for (prefix, suffix, count) in [("[", "]", 240), ("(", ")", 240), ("f(", ")", 120)] {
            parse_ok(&format!(
                "fn main() {{\n    {}0{}\n}}\n",
                prefix.repeat(count),
                suffix.repeat(count)
            ));
        }
        parse_ok(&format!(
            "fn f(value: {}Int{}) {{}}\n",
            "List<".repeat(240),
            ">".repeat(240)
        ));
        parse_ok(&format!(
            "fn f({}value{}: Int) {{}}\n",
            "(".repeat(240),
            ")".repeat(240)
        ));
        parse_ok(&format!(
            "fn main() {{ f<{}Int{}>(0) }}\n",
            "List<".repeat(240),
            ">".repeat(240)
        ));
        parse_ok(&format!(
            "fn main() {{ {}{{ 0 }} }}\n",
            "if true { 0 } else ".repeat(200)
        ));
        parse_ok(&format!(
            "fn main() {{ {}0{} }}\n",
            "while true { ".repeat(200),
            " }".repeat(200)
        ));
    })
    .join()
    .expect("nested grammar parses on the default stack");
}

#[test]
fn grammar_continuations_preserve_mixed_contexts_and_following_items() {
    std::thread::spawn(|| {
        let mut expression = "0".to_string();
        for level in 0..80 {
            expression = match level % 8 {
                0 => format!("({expression})"),
                1 => format!("[\"key\": {expression}]"),
                2 => format!("f(value: {expression})"),
                3 => format!("if true {{ {expression} }} else {{ 0 }}"),
                4 => format!("match 0 {{ _ if true => {expression} }}"),
                5 => format!("fn((value): (Int)) -> Int {{ {expression} }}"),
                6 => format!("\"value {{{expression}}}\""),
                _ => format!("match 0 {{ \"{{{expression}}}\" => 0 }}"),
            };
        }
        let source = format!("fn main() {{\n    {expression}\n}}\nfn later() {{ 1 }}\n");
        let parsed = parse_ok(&source);
        assert_eq!(
            parsed
                .tree
                .nodes
                .iter()
                .filter(|node| node.kind == FnItem)
                .count(),
            2
        );
    })
    .join()
    .expect("mixed grammar contexts resume on the default stack");
}

#[test]
fn item_forms_parse_cleanly() {
    let parsed = parse_ok("import std.fs as files\n");
    let import = parsed
        .tree
        .node_of(parsed.tree.root, ImportItem)
        .expect("an import");
    assert!(parsed.tree.node_of(import, ImportBinding).is_some());
    parse_ok("pub struct Point {\n    x: Float\n    y: Float\n}\n");
    parse_ok("enum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\n");
    parse_ok("let LIMIT = 100\n");
    parse_ok("fn main() uses io {\n    print(\"hi\")\n}\n");
    parse_ok("test \"adds\" {\n    assert 1 + 1 == 2\n}\n");
}

#[test]
fn interface_and_conform_declarations_parse_into_their_own_nodes() {
    let source = "pub interface Sink<Item> {\n    /// Takes one item.\n    fn take(sink: inout Self, item: Item) uses io\n    fn count(sink: Self) -> Int\n}\n\nconform shapes.Buffer<T: Show> to Sink<T> {\n    pub fn take(buffer: inout Buffer<T>, item: T) uses io {\n        print(\"{item}\")\n    }\n\n    fn count(buffer: Buffer<T>) -> Int {\n        0\n    }\n}\n";
    let parsed = parse_ok(source);
    let tree = &parsed.tree;
    let interface = tree
        .node_of(tree.root, InterfaceItem)
        .expect("an interface");
    assert!(tree.node_of(interface, GenericParamList).is_some());
    let requirements: Vec<_> = tree.nodes_of(interface, RequirementItem).collect();
    assert_eq!(requirements.len(), 2);
    assert!(tree.node_of(requirements[0], UsesClause).is_some());
    assert!(tree.node_of(requirements[0], Block).is_none());
    let conform = tree.node_of(tree.root, ConformItem).expect("a conformance");
    let target = tree.node_of(conform, ConformTarget).expect("its type");
    let params = tree
        .node_of(target, GenericParamList)
        .expect("its parameters");
    let param = tree.node_of(params, GenericParam).expect("a parameter");
    assert!(tree.node_of(param, PathType).is_some(), "a bound is a type");
    assert!(tree.node_of(conform, PathType).is_some());
    assert_eq!(tree.nodes_of(conform, FnItem).count(), 2);
}

#[test]
fn a_bound_is_written_as_a_type() {
    let parsed = parse_ok(
        "fn total<I: Iterator<Int>, T: shapes.Describe + Show>(items: I, value: T) {\n}\n",
    );
    let tree = &parsed.tree;
    let function = tree.node_of(tree.root, FnItem).expect("a function");
    let params = tree
        .node_of(function, GenericParamList)
        .expect("parameters");
    let bounds: Vec<usize> = tree
        .nodes_of(params, GenericParam)
        .map(|param| tree.nodes_of(param, PathType).count())
        .collect();
    assert_eq!(bounds, vec![1, 2]);
    for source in ["fn f<T: >() {\n}\n", "fn f<T: + Ord>() {\n}\n"] {
        reconstructs(source);
        assert_eq!(parse_codes(source), vec!["expected-type"], "{source}");
    }
}

#[test]
fn a_malformed_interface_or_conformance_is_one_refusal_per_mistake() {
    for (source, expected) in [
        (
            "interface Describe {\n    fn describe(value: Self) -> String {\n        \"x\"\n    }\n}\n",
            vec!["requirement-body"],
        ),
        (
            "interface Describe {\n    let limit = 3\n    fn describe(value: Self) -> String\n}\n",
            vec!["expected-requirement"],
        ),
        (
            "conform Point to Describe {\n    let limit = 3\n}\n",
            vec!["expected-implementation"],
        ),
        (
            "pub conform Point to Describe {\n}\n",
            vec!["pub-conformance"],
        ),
        ("conform Point Describe {\n}\n", vec!["expected"]),
    ] {
        reconstructs(source);
        let codes = parse_codes(source);
        for code in codes.iter().filter(|code| **code != "expected") {
            assert!(crate::explain::explain(code).is_some(), "`{code}`");
        }
        assert_eq!(codes, expected, "{source}");
    }
}

#[test]
fn an_import_without_as_parses_and_is_reported_by_lowering() {
    parse_ok("import std.fs\n");
    assert_eq!(parse_codes("import std.fs as\n"), vec!["expected"]);
}

#[test]
fn a_leading_operator_continues_its_line() {
    for operator in [
        "&&", "||", "??", "==", "!=", "<", "<=", ">", ">=", "+", "*", "/", "%",
    ] {
        parse_ok(&format!(
            "fn f() {{\n    let x = a\n        {operator} b\n}}\n"
        ));
    }
    parse_ok("fn f() {\n    let x = a\n        - b\n}\n");
    assert_eq!(
        parse_codes("fn f() {\n    let x = a\n        -b\n}\n"),
        Vec::<&str>::new()
    );
    assert!(
        parse_codes("fn f() {\n    let x = a\n        ..b\n}\n").contains(&"expected-expression"),
        "`..` opens a rest-pattern and must not continue a line"
    );
    parse_ok(
        "fn f(u: User) -> Int {\n    match u {\n        User(id: n,\n            ..) => n\n    }\n}\n",
    );

    let source = "fn f() {\n    let x = a\n        -";
    let lexed = lex(source);
    let parsed = parse(source, &lexed);
    assert_eq!(
        parsed
            .tree
            .nodes
            .iter()
            .filter(|node| node.kind == ExprStmt)
            .count(),
        0,
        "the synthetic EOF is not an operand touching `-`"
    );
}

#[test]
fn function_signature_forms_parse_cleanly() {
    parse_ok("fn f(a: Int, b: inout List<Int>, c: Int = 3) -> Int {\n    a\n}\n");
    parse_ok("fn optional(a: Int?, b: List<String?>?) -> Int? {\n    a\n}\n");
    parse_ok(
        "fn load(path: String) -> Result<List<String>, fs.Error>\n    uses fs.read\n{\n    try fs.read_text(path)\n}\n",
    );
    parse_ok("fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    p\n}\n");
}

#[test]
fn question_is_specific_to_optional_types() {
    assert_eq!(
        parse_codes("fn f() {\n    let x = a ? b\n}\n"),
        vec!["bare-question"]
    );
    assert_eq!(
        parse_codes("fn f(x: Int??) {\n}\n"),
        vec!["optional-type-nesting"]
    );
}

#[test]
fn statement_termination_and_continuation() {
    parse_ok(
        "fn f() {\n    let total = price +\n        tax\n    let x = raw\n        .trim()\n        .to_lower()\n}\n",
    );
    parse_ok(
        "fn f() {\n    let x = raw.\n        trim().\n        to_lower()\n    let y = user?.\n        address?.\n        city\n    let z = user\n        ?.address\n        ?.city\n}\n",
    );
    parse_ok("fn f() {\n    let p = Point(\n        x: 1.0,\n        y: 2.0,\n    )\n}\n");
}

#[test]
fn loop_forms_have_one_spelling_each() {
    parse_ok("fn f() {\n    for user in users {\n        print(user)\n    }\n}\n");
    parse_ok("fn f() {\n    for inout user in &users {\n        user.active = true\n    }\n}\n");
    parse_ok("fn f() {\n    for i in 0..10 {\n        print(\"{i}\")\n    }\n}\n");
    parse_ok("fn f() {\n    while count < limit {\n        count += 1\n    }\n}\n");
    parse_ok("fn f() {\n    loop {\n        break\n    }\n}\n");
    parse_ok("fn f() {\n    for (k, v) in pairs {\n        continue\n    }\n}\n");
    assert_eq!(
        parse_codes("fn f() {\n    for inout x in xs {\n    }\n}\n"),
        vec!["inout-needs-ref"]
    );
    assert_eq!(
        parse_codes("fn f() {\n    for inout x in & xs {\n    }\n}\n"),
        vec!["amp-spacing"]
    );
}

#[test]
fn an_unclosed_for_head_stops_at_eof() {
    for source in [
        "fn f() {\n    for (x in xs\n}\n",
        "fn f() {\n    for [x in xs\n}\n",
    ] {
        let codes = parse_codes(source);
        assert!(codes.contains(&"expected"), "{codes:?}");
        reconstructs(source);
    }
}

#[test]
fn expression_forms_parse_cleanly() {
    parse_ok(
        "fn f() {\n    let a = counts[w] ?? 0\n    let b = user?.nickname ?? \"anon\"\n    let c = (n % 3, n % 5)\n    (a, b) = (b, a)\n    xs[i] = xs[j - 1]\n    heal(&party.members[i])\n    reverse(&xs[2..8])\n}\n",
    );
    parse_ok(
        "fn f() {\n    let evens = numbers.filter(fn(n) { n % 2 == 0 })\n    let inc = fn(n: Int) -> Int { n + 1 }\n}\n",
    );
    parse_ok(
        "fn f() {\n    let m = [\"a\": 1, \"b\": 2]\n    var e = Map<String, Int>()\n    let xs = [1, 2, 3]\n    let empty: List<Int> = []\n}\n",
    );
}

#[test]
fn type_application_is_a_call_suffix_and_not_a_spacing_rule() {
    for source in [
        "fn f() {\n    let _ = identity<Int>(1)\n}\n",
        "fn f() {\n    let _ = identity < List<Int> > ([])\n}\n",
        "fn f() {\n    let _ = Choice.Value<Map<String, Int>>(Map<String, Int>())\n}\n",
        "fn f() {\n    let _ = apply<fn(Int) -> Int>(identity)\n}\n",
    ] {
        parse_ok(source);
    }

    for source in [
        "fn f() {\n    let _ = left < right\n}\n",
        "fn f() {\n    let _ = left < right && high > low\n}\n",
        "fn f() {\n    let _ = (left < right) == (high > low)\n}\n",
    ] {
        parse_ok(source);
    }

    assert!(!parse_codes("fn f() {\n    let _ = identity<Int>\n}\n").is_empty());
}

#[test]
fn match_arm_forms_parse_cleanly() {
    parse_ok(
        "fn f(n: Int) -> String {\n    match (n % 3, n % 5) {\n        (0, 0) => \"FizzBuzz\"\n        (0, _) => \"Fizz\"\n        _ => \"{n}\"\n    }\n}\n",
    );
    parse_ok(
        "fn f(age: Int) -> Int {\n    match age {\n        0..=4 => 0\n        6 | 7 => 1\n        x if x >= 65 => 6\n        _ => 12\n    }\n}\n",
    );
    parse_ok(
        "fn f(u: User) {\n    match u {\n        User(name, age, ..) => print(name)\n        Shape.Circle(r) => print(\"{r}\")\n        Err(ConfigError.BadPort(raw)) => print(raw)\n    }\n}\n",
    );
}

#[test]
fn strings_with_holes_parse_cleanly() {
    parse_ok(
        "fn f() {\n    print(\"Hello {user.name}, {count + 1} items at {price:.2}\")\n    print(\"words: {text.split(\", \").len()}\")\n}\n",
    );
}

#[test]
fn malformed_loop_shapes_are_rejected_once() {
    for (source, code) in [
        ("fn f() {\n    while {\n    }\n}\n", "while-needs-condition"),
        (
            "fn f() {\n    loop x < 3 {\n    }\n}\n",
            "loop-has-condition",
        ),
    ] {
        assert_eq!(parse_codes(source), vec![code], "{source}");
        reconstructs(source);
    }
}

#[test]
fn for_requires_an_iteration_header() {
    for source in [
        "fn f() {\n    for x < 3 {\n    }\n}\n",
        "fn f() {\n    for {\n    }\n}\n",
    ] {
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert!(!parsed.diagnostics.is_empty(), "{source}");
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.fixits.is_empty()),
            "{source}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
    }
}

#[test]
fn a_let_condition_tests_an_if_or_a_while() {
    for (source, owner) in [
        (
            "fn f() {\n    if let Some(x) = y { x } else { 0 }\n}\n",
            IfExpr,
        ),
        (
            "fn f() {\n    if c { 1 } else if let Ok(x) = r { x } else { 0 }\n}\n",
            IfExpr,
        ),
        (
            "fn f() {\n    while let Some(top) =\n        q.pop() {\n    }\n}\n",
            WhileStmt,
        ),
    ] {
        let parsed = parse_ok(source);
        let tree = &parsed.tree;
        let owners: Vec<_> = (0..tree.nodes.len() as u32)
            .map(NodeId)
            .filter(|&id| tree.node_of(id, LetCondition).is_some())
            .map(|id| tree.kind(id))
            .collect();
        assert_eq!(owners, [owner], "{source}");
    }
    assert_eq!(
        parse_codes("fn f() {\n    if let Some(x) y {\n    }\n}\n").first(),
        Some(&"expected")
    );
    assert_eq!(
        parse_codes("fn f() {\n    let x = let y = 1\n}\n").first(),
        Some(&"expected-expression")
    );
}

#[test]
fn ordering_chains_run_in_one_direction() {
    for chain in [
        "a < b < c",
        "a <= b < c <= d",
        "a > b >= c",
        "a >= b > c >= d",
    ] {
        let source = format!("fn f() {{\n    let x = {chain}\n}}\n");
        assert_eq!(parse_codes(&source), Vec::<&str>::new(), "{chain}");
    }
    for chain in [
        "a < b > c",
        "a <= b >= c",
        "a == b == c",
        "a < b == c",
        "a != b < c",
        "a > b <= c",
    ] {
        let source = format!("fn f() {{\n    let x = {chain}\n}}\n");
        assert_eq!(parse_codes(&source), vec!["comparison-chain"], "{chain}");
    }
    assert_eq!(
        parse_codes("fn f() {\n    let x = (a < b) < c && c < d\n}\n"),
        Vec::<&str>::new()
    );
}

#[test]
fn a_tight_minus_after_a_space_is_ambiguous() {
    assert!(parse_codes("fn f() {\n    let x = a -c\n}\n").contains(&"ambiguous-minus"));
    assert_eq!(
        parse_codes("fn f() {\n    let x = a - c\n}\n"),
        Vec::<&str>::new()
    );
    assert_eq!(
        parse_codes("fn f() {\n    let x = a-c\n}\n"),
        Vec::<&str>::new()
    );
}

#[test]
fn bare_try_at_line_end_rejected() {
    assert!(
        parse_codes("fn f() {\n    let x = try\n        parse(y)\n}\n").contains(&"try-newline")
    );
}

#[test]
fn deterministic_is_a_keyword_only_after_scope() {
    assert!(parse_codes("fn f() {\n    scope deterministic {\n    }\n}\n").is_empty());
    assert_eq!(
        parse_codes("fn f() {\n    let deterministic = 1\n}\n"),
        vec!["reserved-word"]
    );
    assert!(
        parse_codes("fn f() {\n    scope\n    deterministic {\n    }\n}\n").contains(&"expected")
    );
}

#[test]
fn newline_ends_statement_before_paren() {
    let source = "fn g() {\n    let a = f\n    (x)\n}\n";
    let lexed = lex(source);
    let parsed = parse(source, &lexed);
    assert_eq!(parsed.diagnostics, vec![]);
    let tree = &parsed.tree;
    let root = tree.root;
    let f = tree.node_of(root, FnItem).unwrap();
    let block = tree.node_of(f, Block).unwrap();
    assert_eq!(tree.child_nodes(block).count(), 2);
}

#[test]
fn only_an_item_header_wraps_before_its_brace() {
    for source in [
        "fn f()\n{\n}\n",
        "fn f()\n    -> Int\n{\n    1\n}\n",
        "fn f() -> Int\n    uses io\n{\n    1\n}\n",
        "test \"t\"\n{\n}\n",
    ] {
        assert_eq!(parse_codes(source), Vec::<&str>::new(), "{source:?}");
    }
    for source in [
        "fn f() {\n    scope\n    {\n    }\n}\n",
        "fn f() {\n    if true\n    {\n    }\n}\n",
        "fn f() {\n    for x in xs\n    {\n    }\n}\n",
        "fn f() {\n    match x\n    {\n    }\n}\n",
    ] {
        assert!(
            parse_codes(source).contains(&"expected"),
            "{source:?} was accepted"
        );
    }
}

#[test]
fn a_string_left_open_at_the_end_is_refused_once() {
    for source in [
        include_str!(
            "../../../tests/fixtures/embedded/syntax-errors/strings/a_string_left_open_at_the_end_is_refused_once-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/syntax-errors/strings/a_string_left_open_at_the_end_is_refused_once-02.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/syntax-errors/strings/a_string_left_open_at_the_end_is_refused_once-03.wzi"
        ),
    ] {
        let lexed = lex(source);
        assert_eq!(parse(source, &lexed).diagnostics.len(), 1, "{source:?}");
    }
}
