use wizc::syntax::{lexer, parser};

fn check_codes(source: &str) -> Vec<String> {
    let lexed = lexer::lex(source);
    assert_eq!(lexed.diagnostics, vec![], "lex errors");
    let parsed = parser::parse(source, &lexed);
    assert_eq!(parsed.diagnostics, vec![], "parse errors");
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    assert_eq!(lowered.diagnostics, vec![], "lowering errors");
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
    checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.code.to_string()))
        .collect()
}

fn assert_clean(source: &str) {
    let codes = check_codes(source);
    assert!(codes.is_empty(), "expected clean, got {codes:?}\n{source}");
}

fn assert_code(source: &str, code: &str) {
    let codes = check_codes(source);
    assert!(
        codes.iter().any(|c| c == code),
        "expected [{code}], got {codes:?}\n{source}"
    );
}

// ---- bindings and mutation ----

#[test]
fn let_is_immutable() {
    assert_code("fn f() {\n    let x = 1\n    x = 2\n}\n", "immutable");
    assert_code(
        "struct P {\n    x: Float\n}\nfn f() {\n    let p = P(x: 1.0)\n    p.x = 2.0\n}\n",
        "immutable",
    );
    assert_clean("fn f() {\n    var x = 1\n    x = 2\n    x += 1\n}\n");
}

/// The text of a diagnostic, for the cases where the text is the point.
fn check_messages(source: &str) -> Vec<String> {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
    checked
        .module_tables
        .iter()
        .flat_map(|t| t.diagnostics.iter().map(|d| d.message.clone()))
        .collect()
}

#[test]
fn assigning_unknown_name_suggests() {
    assert_code(
        "fn f() {\n    var counter = 0\n    countr = 10\n}\n",
        "unknown-name",
    );
    // Reading a name and assigning to it are the same mistake, and used to get
    // different help: only the reading side offered a spelling.
    for source in [
        "fn f() {\n    var counter = 0\n    countr = 10\n}\n",
        "fn f() -> Int {\n    let counter = 0\n    countr\n}\n",
    ] {
        assert!(
            check_messages(source)
                .iter()
                .any(|m| m.contains("did you mean `counter`")),
            "{source}"
        );
    }
}

/// A bare variant name is the mistake this language invites: patterns take one,
/// and `Some`, `None`, `Ok` and `Err` are written bare because the prelude
/// exports them. Edit distance answered with whatever was spelled nearest — a
/// bare `Red` was told to try the prelude's `get` — which points away from the
/// fix rather than at it.
#[test]
fn a_bare_variant_is_told_which_enum_it_belongs_to() {
    let messages =
        check_messages("enum Color {\n    Red\n    Green\n}\nfn f() -> Color {\n    Red\n}\n");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("did you mean `Color.Red`")),
        "{messages:?}"
    );
}

#[test]
fn same_scope_shadowing_rejected() {
    assert_code(
        "fn f() {\n    let x = 1\n    let x = 2\n}\n",
        "duplicate-binding",
    );
    assert_clean(
        "fn f() {\n    let x = 1\n    if true {\n        let x = 2\n        let _ = x\n    }\n    let _ = x\n}\n",
    );
}

// ---- numerics and operators ----

#[test]
fn int_float_never_mix() {
    assert_code("fn f() {\n    let x = 1 + 2.0\n}\n", "type-mismatch");
    assert_clean("fn f() {\n    let x = Float(1) + 2.0\n    let _ = x\n}\n");
}

#[test]
fn no_string_plus() {
    assert_code(
        "fn f(a: String, b: String) -> String {\n    a + b\n}\n",
        "no-string-plus",
    );
}

#[test]
fn conditions_must_be_bool() {
    assert_code(
        "fn f(n: Int) {\n    if n {\n        print(\"x\")\n    }\n}\n",
        "type-mismatch",
    );
    assert_code(
        "fn f(n: Int) {\n    for n {\n        break\n    }\n}\n",
        "type-mismatch",
    );
}

#[test]
fn fn_values_are_not_comparable() {
    assert_code(
        "fn g(n: Int) -> Int {\n    n\n}\nfn f() {\n    let _ = g == g\n}\n",
        "missing-bound",
    );
}

#[test]
fn or_else_needs_option() {
    assert_code("fn f() {\n    let x = 1 ?? 2\n}\n", "type-mismatch");
    assert_clean("fn f(o: Option<Int>) {\n    let x = o ?? 2\n    let _ = x\n}\n");
}

// ---- statements ----

#[test]
fn unused_results_are_errors() {
    assert_code("fn f(xs: List<Int>) {\n    xs.len()\n}\n", "unused-result");
    assert_clean("fn f(xs: List<Int>) {\n    let _ = xs.len()\n}\n");
    assert_clean("fn f() uses io {\n    print(\"effect\")\n}\n");
}

#[test]
fn break_outside_loop() {
    assert_code("fn f() {\n    break\n}\n", "outside-loop");
}

#[test]
fn if_as_value_needs_else() {
    assert_code(
        "fn f(c: Bool) {\n    let x = if c { 1 }\n}\n",
        "type-mismatch",
    );
    assert_clean("fn f(c: Bool) {\n    let x = if c { 1 } else { 2 }\n    let _ = x\n}\n");
}

// ---- calls: labels, defaults, inout ----

#[test]
fn wrong_label_rejected() {
    assert_code(
        "fn resize(img: Int, width: Int = 1) -> Int {\n    img + width\n}\nfn f() {\n    let _ = resize(1, wdith: 3)\n}\n",
        "unknown-label",
    );
}

#[test]
fn defaults_cover_missing_args() {
    assert_clean(
        "fn clamp(x: Int, low: Int = 0, high: Int = 100) -> Int {\n    if x < low { low } else if x > high { high } else { x }\n}\nfn f() {\n    let _ = clamp(-5)\n    let _ = clamp(50, high: 10)\n    let _ = clamp(5, 0, 10)\n}\n",
    );
    assert_code(
        "fn two(a: Int, b: Int) -> Int {\n    a + b\n}\nfn f() {\n    let _ = two(1)\n}\n",
        "missing-arg",
    );
}

#[test]
fn default_must_be_const() {
    assert_code(
        "fn now() -> Int {\n    7\n}\nfn f(t: Int = now()) -> Int {\n    t\n}\n",
        "const-expr",
    );
}

/// A default is evaluated where the caller stands, so nothing inside the
/// function is in scope in one.
///
/// The parameters are declared before their defaults are checked, so the names
/// resolved and every other const rule let a bare name through. The checker
/// promised a value that no frame held: both backends indexed past the end of
/// one, and `fn f(m: Int = n, n: Int = 1)` printed an empty string on the way.
#[test]
fn a_default_cannot_read_a_parameter() {
    for source in [
        "fn f(n: Int, m: Int = n) -> Int {\n    m\n}\n",
        "fn f(m: Int = m) -> Int {\n    m\n}\n",
        "fn f(m: Int = n, n: Int = 1) -> Int {\n    m\n}\n",
    ] {
        assert_code(source, "const-expr");
    }
    // What a default may still read: a literal, arithmetic on one, and a
    // top-level constant.
    assert!(
        check_messages(
            "let k = 7\nfn f(a: Int = 5, b: Int = 2 + 3, c: Int = k) -> Int {\n    a + b + c\n}\n"
        )
        .is_empty()
    );
}

#[test]
fn inout_requires_ref_at_call() {
    let program = "fn bump(x: inout Int) {\n    x += 1\n}\n";
    assert_code(
        &format!("{program}fn f() {{\n    var n = 0\n    bump(n)\n}}\n"),
        "inout-needs-ref",
    );
    assert_code(
        &format!("{program}fn f() {{\n    let n = 0\n    bump(&n)\n}}\n"),
        "immutable",
    );
    assert_clean(&format!(
        "{program}fn f() {{\n    var n = 0\n    bump(&n)\n    let _ = n\n}}\n"
    ));
}

#[test]
fn ref_on_plain_param_rejected() {
    assert_code(
        "fn g(x: Int) -> Int {\n    x\n}\nfn f() {\n    var n = 0\n    let _ = g(&n)\n}\n",
        "ref-not-inout",
    );
}

#[test]
fn exclusivity_enforced() {
    let sw = "fn swap2(a: inout Int, b: inout Int) {\n    let t = a\n    a = b\n    b = t\n}\n";
    assert_code(
        &format!("{sw}fn f() {{\n    var x = 1\n    swap2(&x, &x)\n}}\n"),
        "exclusivity",
    );
    assert_clean(&format!(
        "struct P {{\n    x: Int\n    y: Int\n}}\n{sw}fn f() {{\n    var p = P(x: 1, y: 2)\n    swap2(&p.x, &p.y)\n    let _ = p\n}}\n"
    ));
    assert_code(
        &format!("{sw}fn f() {{\n    var xs = [1, 2]\n    swap2(&xs[0], &xs[1])\n}}\n"),
        "exclusivity",
    );
    assert_code(
        "fn g(a: inout Int, b: Int) {\n    a += b\n}\nfn f() {\n    var x = 1\n    g(&x, x)\n}\n",
        "exclusivity",
    );
}

#[test]
fn a_closure_is_an_access_to_what_it_captures() {
    // A non-escaping closure captures an enclosing `var` by reference
    // ([spec/05] §closure capture), so a closure written in a call that also
    // passes that variable `inout` reads — or writes — storage the call is
    // holding. An audit found the VM handing such a closure the `()` hole
    // ownership threading leaves behind, and crashing on it.
    for source in [
        // reads it
        "fn call_it(v: inout Int, f: fn() -> Int) -> Int {\n    f()\n}\nfn g() -> Int {\n    var x = 5\n    call_it(&x, fn() { x + 1 })\n}\n",
        // writes it
        "fn set(v: inout Int, f: fn()) {\n    f()\n    v = 99\n}\nfn g() {\n    var xs = [1, 2, 3]\n    set(&xs[2], fn() { xs = [1] })\n}\n",
        // reaches it through a path
        "fn call_it(v: inout Int, f: fn() -> Int) -> Int {\n    f()\n}\nfn g() -> Int {\n    var xs = [1, 2, 3]\n    call_it(&xs[0], fn() { xs[0] })\n}\n",
    ] {
        assert_code(source, "exclusivity");
    }

    // A closure that touches something else entirely is still fine.
    assert_clean(
        "fn call_it(v: inout Int, f: fn() -> Int) -> Int {\n    f()\n}\nfn g() -> Int {\n    var x = 5\n    var y = 1\n    call_it(&x, fn() { y + 1 })\n}\n",
    );
}

/// core.md §4: the walk that finds what a call reads must be total over the
/// term syntax — a form it does not visit is a form that can read storage
/// while the call holds it.
///
/// A path stopped at the place it named and never looked at the subscripts it
/// walked through, so `ys[xs.len() - 3].a` read `xs` in silence while the
/// identical `ys[0].a + xs.len()` was refused.
#[test]
fn a_subscript_inside_a_path_is_an_access_too() {
    let take = "struct S {
    a: Int
}
fn take(xs: inout List<Int>, v: Int) {
    xs.push(v)
}
";
    for read in ["ys[xs.len() - 3].a", "ys[0].a + xs.len()", "ys[xs.len()].a"] {
        assert_code(
            &format!(
                "{take}fn g() {{
    var xs = [1, 2, 3]
    let ys = [S(a: 7)]
    take(&xs, {read})
}}
"
            ),
            "exclusivity",
        );
    }
    // A subscript that reads something else is still fine.
    assert_clean(&format!(
        "{take}fn g() {{
    var xs = [1, 2, 3]
    let ys = [S(a: 7)]
    let i = 0
    take(&xs, ys[i].a)
}}
"
    ));
}

#[test]
fn exclusivity_is_about_storage_not_about_names() {
    // "No other access to *overlapping storage*" (spec 02). A disjoint field
    // is not overlapping storage, so reading one while the other is inout is
    // allowed — it used to be rejected for sharing a name.
    assert_clean(
        "struct P {\n    x: Int\n    y: Int\n}\nfn bump(n: inout Int, by: Int) {\n    n += by\n}\n\
         fn f() {\n    var p = P(x: 1, y: 2)\n    bump(&p.x, p.y)\n    let _ = p\n}\n",
    );
    // A place's own path is evaluated before the call takes anything, so it
    // is not a read of what the call is about to take.
    assert_clean(
        "fn bump(n: inout Int, by: Int) {\n    n += by\n}\n\
         fn f() {\n    var xs = [1, 2]\n    bump(&xs[xs.len() - 1], 10)\n    let _ = xs\n}\n",
    );
    // Another argument's path is a read, and it used to slip through because
    // only non-`&` arguments were checked.
    assert_code(
        "fn two(a: inout List<Int>, b: inout List<Int>) {\n    a.push(1)\n    b.push(2)\n}\n\
         fn f() {\n    var xs = [1, 2, 3]\n    var ys = [[9], [8]]\n    two(&xs, &ys[xs.len() - 3])\n}\n",
        "exclusivity",
    );
    // A receiver taken by value is not storage the call holds, so reading it
    // again is not a violation — it used to be one for any dot-call.
    assert_clean(
        "fn tally(xs: List<Int>, n: Int) -> Int {\n    xs.len() + n\n}\n\
         fn f() -> Int {\n    let xs = [1, 2, 3]\n    xs.tally(xs.len())\n}\n",
    );
    // An `inout` receiver still is.
    assert_code(
        "fn f() {\n    var xs = [1, 2, 3]\n    xs.push(xs.len())\n}\n",
        "exclusivity",
    );
    // Reading the whole thing overlaps every path into it.
    assert_code(
        "struct P {\n    x: Int\n    y: Int\n}\nfn take(n: inout Int, p: P) {\n    n += p.y\n}\n\
         fn f() {\n    var p = P(x: 1, y: 2)\n    take(&p.x, p)\n}\n",
        "exclusivity",
    );
}

// ---- structs and enums ----

#[test]
fn struct_construction_needs_all_labels() {
    let s = "struct User {\n    id: Int\n    name: String\n}\n";
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(1, \"a\")\n}}\n"),
        "labels-required",
    );
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(id: 1)\n}}\n"),
        "missing-fields",
    );
    assert_code(
        &format!("{s}fn f() {{\n    let _ = User(id: 1, name: \"a\", age: 3)\n}}\n"),
        "unknown-field",
    );
    assert_clean(&format!(
        "{s}fn f() {{\n    let _ = User(id: 1, name: \"a\")\n}}\n"
    ));
}

#[test]
fn ctor_is_a_function_value() {
    assert_clean(
        "struct Wrap {\n    value: Int\n}\nfn f(xs: List<Int>) -> List<Wrap> {\n    xs.map(Wrap)\n}\n",
    );
}

#[test]
fn generics_infer() {
    assert_clean(
        "struct Pair<A, B> {\n    first: A\n    second: B\n}\nfn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    Pair(first: p.second, second: p.first)\n}\nfn f() {\n    let p = Pair(first: 1, second: \"a\")\n    let q = swap_pair(p)\n    let _ = q.first.len()\n    let _ = q.second + 1\n}\n",
    );
}

// ---- match ----

#[test]
fn non_exhaustive_match_rejected() {
    assert_code(
        "enum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\nfn f(s: Shape) -> Float {\n    match s {\n        Circle(r) => r\n        Rect(w, h) => w * h\n    }\n}\n",
        "non-exhaustive",
    );
    assert_code(
        "fn f(b: Bool) -> Int {\n    match b {\n        true => 1\n    }\n}\n",
        "non-exhaustive",
    );
    assert_code(
        "fn f(n: Int) -> Int {\n    match n {\n        0..=10 => 1\n    }\n}\n",
        "non-exhaustive",
    );
}

#[test]
fn guards_do_not_count_for_exhaustiveness() {
    assert_code(
        "fn f(n: Int) -> Int {\n    match n {\n        x if x < 0 => 0\n        x if x >= 0 => 1\n    }\n}\n",
        "non-exhaustive",
    );
    assert_clean(
        "fn f(n: Int) -> String {\n    match n {\n        x if x < 0 => \"neg\"\n        0 => \"zero\"\n        _ => \"pos\"\n    }\n}\n",
    );
}

#[test]
fn unreachable_arm_rejected() {
    assert_code(
        "fn f(n: Int) -> Int {\n    match n {\n        _ => 0\n        1 => 1\n    }\n}\n",
        "unreachable-arm",
    );
    assert_code(
        "fn f(o: Option<Int>) -> Int {\n    match o {\n        Some(x) => x\n        None => 0\n        Some(_) => 9\n    }\n}\n",
        "unreachable-arm",
    );
}

#[test]
fn or_patterns_bind_consistently() {
    assert_clean(
        "enum E {\n    A(Int)\n    B(Int)\n    C\n}\nfn f(e: E) -> Int {\n    match e {\n        A(n) | B(n) => n\n        C => 0\n    }\n}\n",
    );
    assert_code(
        "enum E {\n    A(Int)\n    B(Int)\n    C\n}\nfn f(e: E) -> Int {\n    match e {\n        A(n) | B(m) => 0\n        C => 0\n    }\n}\n",
        "or-pattern-bindings",
    );
}

#[test]
fn struct_patterns_check_fields() {
    let s = "struct User {\n    id: Int\n    name: String\n    age: Int\n}\n";
    assert_clean(&format!(
        "{s}fn f(u: User) -> Int {{\n    match u {{\n        User(name, age, ..) => name.len() + age\n    }}\n}}\n"
    ));
    assert_code(
        &format!(
            "{s}fn f(u: User) -> Int {{\n    match u {{\n        User(id, name) => id\n    }}\n}}\n"
        ),
        "missing-fields",
    );
}

// ---- errors and try ----

#[test]
fn try_needs_result_return() {
    assert_code(
        "fn parse(s: String) -> Result<Int, ParseError> {\n    s.parse_int()\n}\nfn f(s: String) -> Int {\n    try parse(s)\n}\n",
        "try-needs-result",
    );
    assert_clean(
        "fn parse(s: String) -> Result<Int, ParseError> {\n    s.parse_int()\n}\nfn f(s: String) -> Result<Int, ParseError> {\n    let n = try parse(s)\n    Ok(n + 1)\n}\n",
    );
}

#[test]
fn try_operand_must_be_result() {
    assert_code(
        "fn f(o: Option<Int>) -> Result<Int, ParseError> {\n    let n = try o\n    Ok(n)\n}\n",
        "try-operand",
    );
}

/// `try` binds at the unary level ([ADR-0043]), so its operand is the
/// expression immediately to its right and never reaches past an operator.
/// Each of these used to be one `try` swallowing the whole line.
///
/// [ADR-0043]: ../../../docs/decisions/0043-try-precedence.md
#[test]
fn try_takes_one_operand_not_the_line() {
    const PARSE: &str = "fn parse(s: String) -> Result<Int, ParseError> {\n    s.parse_int()\n}\n";
    for body in [
        "    Ok(try parse(a) + try parse(b))\n",
        "    Ok(1 + try parse(a) + 2)\n",
        "    Ok(try parse(a) * 2)\n",
        "    Ok(try parse(a) + 1)\n",
    ] {
        let source =
            format!("{PARSE}fn f(a: String, b: String) -> Result<Int, ParseError> {{\n{body}}}\n");
        assert_clean(&source);
    }
}

/// A chain is postfix, so it still binds tighter than `try` and is marked
/// once — the property the prefix form was chosen for.
#[test]
fn try_still_covers_a_whole_chain() {
    assert_clean(
        "fn parse(s: String) -> Result<Int, ParseError> {\n    s.parse_int()\n}\nfn f(s: String) -> Result<Int, ParseError> {\n    Ok(try s.trim().parse_int())\n}\n",
    );
}

/// And the forms that do work are untouched — a `try` with nothing after it
/// needs no parentheses.
#[test]
fn a_try_with_nothing_after_it_is_ordinary() {
    const PARSE: &str = "fn parse(s: String) -> Result<Int, ParseError> {\n    s.parse_int()\n}\n";
    for body in [
        "    Ok((try parse(a)) + (try parse(b)))\n",
        "    Ok(1 + (try parse(a)))\n",
        "    let n = try parse(a)\n    Ok(n)\n",
    ] {
        let source =
            format!("{PARSE}fn f(a: String, b: String) -> Result<Int, ParseError> {{\n{body}}}\n");
        assert_clean(&source);
    }
}

// ---- UFCS ----

#[test]
fn ufcs_dot_and_free_form_agree() {
    assert_clean(
        "struct Point {\n    x: Float\n    y: Float\n}\nfn scaled(p: Point, k: Float) -> Point {\n    Point(x: p.x * k, y: p.y * k)\n}\nfn f(p: Point) -> Point {\n    let a = p.scaled(2.0)\n    scaled(a, 3.0)\n}\n",
    );
}

#[test]
fn ambiguous_ufcs_rejected() {
    assert_code(
        "fn len(s: String) -> Int {\n    99\n}\nfn f(s: String) -> Int {\n    s.len()\n}\n",
        "ambiguous-call",
    );
}

#[test]
fn inout_first_param_dot_callable() {
    assert_clean("fn f() {\n    var xs = [1, 2]\n    xs.push(3)\n    let _ = xs.len()\n}\n");
    assert_code(
        "fn f() {\n    let xs = [1, 2]\n    xs.push(3)\n}\n",
        "immutable",
    );
}

// ---- optional chaining ----

#[test]
fn optional_chaining_flattens() {
    let s = "struct User {\n    name: String\n    nickname: Option<String>\n}\n";
    assert_clean(&format!(
        "{s}fn f(u: Option<User>) -> String {{\n    u?.nickname ?? \"anon\"\n}}\n"
    ));
    assert_clean(&format!(
        "{s}fn f(u: Option<User>) -> Int {{\n    u?.name?.len() ?? 0\n}}\n"
    ));
    assert_code(
        "fn f(n: Int) -> Int {\n    n?.abs() ?? 0\n}\n",
        "type-mismatch",
    );
}

// ---- closures ----

#[test]
fn closure_params_infer_from_context() {
    assert_clean("fn f(xs: List<Int>) -> List<Int> {\n    xs.filter(fn(n) { n % 2 == 0 })\n}\n");
    assert_clean("fn f(xs: List<Int>) -> List<String> {\n    xs.map(fn(n) { \"{n}\" })\n}\n");
}

#[test]
fn nonescaping_closures_may_mutate_captures() {
    assert_clean(
        "fn f(xs: List<Int>) -> Int {\n    var total = 0\n    let _ = xs.map(fn(n) {\n        total += n\n        n\n    })\n    total\n}\n",
    );
}

#[test]
fn escaping_closures_cannot_mutate_captures() {
    // spec/05 names this error. It used to come out as `immutable`, telling the
    // author to declare `var` on a variable already declared `var` — which
    // sends them looking for a typo instead of at the closure.
    assert_code(
        "fn f() -> fn() -> Int {\n    var count = 0\n    fn() {\n        count += 1\n        count\n    }\n}\n",
        "escaping-capture",
    );
    // A struct field is a store, so a closure written there outlives the frame
    // exactly as a returned one does.
    assert_code(
        "struct H {\n    g: fn() -> Int\n}\nfn f() -> H {\n    var count = 0\n    H(g: fn() {\n        count += 1\n        count\n    })\n}\n",
        "escaping-capture",
    );
    // And so does an enum payload.
    assert_code(
        "enum C {\n    Get(fn() -> Int)\n}\nfn f() -> C {\n    var count = 0\n    C.Get(fn() {\n        count += 1\n        count\n    })\n}\n",
        "escaping-capture",
    );
}

/// spec/05: a closure parameter is non-escaping unless the function stores or
/// returns it, and the compiler infers which.
///
/// Both halves matter. Losing the first makes the accumulator idiom the spec
/// prints uncompilable. Losing the second let a closure stored in a struct keep
/// a live reference into a frame that had already returned — through which
/// `inout` handed it the uninitialised hole, and a program that checked clean
/// put `()` into a `List<Int>`.
#[test]
fn a_closure_escapes_exactly_when_the_callee_can_keep_it() {
    // Only ever called, so it cannot outlive the call, so it may mutate.
    assert_clean(
        "fn each(xs: List<Int>, f: fn(Int)) {\n    for x in xs {\n        f(x)\n    }\n}\nfn g() {\n    var total = 0\n    each([1, 2], fn(s) {\n        total += s\n    })\n}\n",
    );
    // Returned.
    assert_code(
        "fn keep(f: fn() -> Int) -> fn() -> Int {\n    f\n}\nfn g() {\n    var n = 0\n    let k = keep(fn() {\n        n += 1\n        n\n    })\n}\n",
        "escaping-capture",
    );
    // Stored in a collection the caller keeps.
    assert_code(
        "fn hold(f: fn() -> Int) -> List<fn() -> Int> {\n    [f]\n}\nfn g() {\n    var n = 0\n    let k = hold(fn() {\n        n += 1\n        n\n    })\n}\n",
        "escaping-capture",
    );
    // A generic parameter is a store as far as this pass can see: `T` comes
    // back out, so whatever went in can outlive the call.
    assert_code(
        "fn id<T>(x: T) -> T {\n    x\n}\nfn g() {\n    var n = 0\n    let k = id(fn() {\n        n += 1\n        n\n    })\n}\n",
        "escaping-capture",
    );
}

#[test]
fn fn_params_do_not_escape() {
    assert_code(
        "fn keep(cb: fn(Int) -> Int) -> fn(Int) -> Int {\n    cb\n}\n",
        "escaping-fn-param",
    );
    assert_clean(
        "fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int {\n    f(f(x))\n}\nfn double(n: Int) -> Int {\n    n * 2\n}\nfn g() -> Int {\n    apply_twice(double, 5)\n}\n",
    );
}

// ---- collections ----

#[test]
fn map_keys_restricted() {
    assert_code(
        "fn f() {\n    var m: Map<Float, Int> = [:]\n    let _ = m.len()\n}\n",
        "map-key-type",
    );
}

#[test]
fn empty_literals_need_context() {
    assert_code(
        "fn f() {\n    let xs = []\n    let _ = xs\n}\n",
        "cannot-infer",
    );
    assert_clean("fn f() {\n    let xs: List<Int> = []\n    let _ = xs\n}\n");
}

#[test]
fn strings_not_position_indexable() {
    assert_code(
        "fn f(s: String) -> String {\n    s[0]\n}\n",
        "no-string-index",
    );
}

// ---- consts ----

#[test]
fn const_cycle_rejected() {
    assert_code("let A = B + 1\nlet B = A + 1\n", "const-cycle");
}

#[test]
fn const_must_be_compile_time() {
    assert_code("fn now() -> Int {\n    7\n}\nlet T = now()\n", "const-expr");
    assert_clean(
        "struct Point {\n    x: Float\n    y: Float\n}\nlet ORIGIN = Point(x: 0.0, y: 0.0)\nlet MAX_RETRIES = 3\nlet GREETING = \"hello {MAX_RETRIES}\"\nfn f() uses io {\n    let _ = ORIGIN.x\n    let _ = MAX_RETRIES\n    print(GREETING)\n}\n",
    );
}

// ---- modules ----

#[test]
fn std_imports_resolve() {
    assert_clean(
        "import std.fs\nimport std.env\n\nfn f() -> Result<String, fs.Error> uses env, fs.read {\n    let args = env.args()\n    let _ = args.len()\n    fs.read_text(\"x.txt\")\n}\n",
    );
    assert_code("import std.net\n", "unknown-module");
}

#[test]
fn project_modules_respect_pub() {
    let geometry = "pub struct Point {\n    x: Float\n    y: Float\n}\n\npub fn area(w: Float, h: Float) -> Float {\n    w * h\n}\n\nfn helper() -> Int {\n    1\n}\n";
    let main = "import geometry\n\nfn f() -> Float {\n    let p = geometry.Point(x: 1.0, y: 2.0)\n    let _ = p\n    geometry.area(3.0, 4.0)\n}\n";
    let check = |main_src: &str| -> Vec<String> {
        let build = |src: &str| {
            let lexed = lexer::lex(src);
            let parsed = parser::parse(src, &lexed);
            wizc::lower::lower(src, &lexed, &parsed.tree).module
        };
        let geo_module = build(geometry);
        let main_module = build(main_src);
        let checked = wizc::check::check_program(
            &[
                ("geometry".to_string(), &geo_module),
                ("main".to_string(), &main_module),
            ],
            1,
        );
        checked
            .module_tables
            .iter()
            .flat_map(|t| t.diagnostics.iter().map(|d| d.code.to_string()))
            .collect()
    };
    assert_eq!(check(main), Vec::<String>::new());
    let private = "import geometry\n\nfn f() -> Int {\n    geometry.helper()\n}\n";
    assert!(check(private).contains(&"private-item".to_string()));
}

#[test]
fn main_signature_validated() {
    assert_code(
        "fn main(x: Int) uses io {\n    print(\"{x}\")\n}\n",
        "main-signature",
    );
}

// ---- structs: Point.x style misuse ----

#[test]
fn enum_needs_variant_construction() {
    assert_code(
        "enum Shape {\n    Empty\n}\nfn f() {\n    let s = Shape\n    let _ = s\n}\n",
        "type-as-value",
    );
    assert_clean(
        "enum Shape {\n    Circle(Float)\n    Empty\n}\nfn f() {\n    let a = Shape.Circle(1.0)\n    let b = Shape.Empty\n    let _ = a\n    let _ = b\n}\n",
    );
}

#[test]
fn a_jump_is_an_expression_and_needs_no_block() {
    // `Some(n) => return Ok(n)` is what the project's own sketches write, and
    // it is now what the language accepts: a jump has type `Never`
    // ([ADR-0045]), so it fits wherever a value is wanted.
    //
    // [ADR-0045]: ../../../docs/decisions/0045-never-expressions.md
    for word in ["return Ok(n)", "break", "continue"] {
        let source = format!(
            "fn take(o: Option<Int>) -> Result<Int, String> {{\n    for i in 0..1 {{\n        match o {{\n            Some(n) => {word}\n            None => {{ }}\n        }}\n    }}\n    Err(\"none\")\n}}\n"
        );
        let parsed = parser::parse(&source, &lexer::lex(&source));
        assert!(
            parsed.diagnostics.is_empty(),
            "{word}: {:?}",
            parsed.diagnostics
        );
    }
}

/// A jump reaches the positions the old rule made unwritable, and each one
/// takes the type the position wants.
#[test]
fn a_jump_fits_where_a_value_is_wanted() {
    assert_clean(
        "fn f(o: Option<Int>) -> Result<Int, String> {\n    let n = o ?? return Err(\"none\")\n    Ok(n)\n}\n",
    );
    assert_clean(
        "fn f(xs: List<Int>) -> Int {\n    var total = 0\n    for x in xs {\n        let step = if x > 0 { x } else { continue }\n        total += step\n    }\n    total\n}\n",
    );
}

// ---- signed literals in patterns ----

/// `Int` is signed, so a pattern can name a negative one.
///
/// A pattern has nothing to subtract from, so the `-` is the number's sign.
/// Reading it as an operator made `match t { -5..=5 => .. }` a syntax error
/// in a language whose integers go both ways.
#[test]
fn a_pattern_may_name_a_negative_int() {
    assert_clean(
        "fn f(n: Int) -> String {\n    match n {\n        -5..=5 => \"near\"\n        _ => \"far\"\n    }\n}\n",
    );
    assert_clean(
        "fn f(n: Int) -> String {\n    match n {\n        -9..=-1 => \"neg\"\n        0 => \"zero\"\n        _ => \"pos\"\n    }\n}\n",
    );
    // The sign belongs to the number, which is the only way to write this one.
    assert_clean(
        "fn f(n: Int) -> String {\n    match n {\n        -9223372036854775808 => \"min\"\n        _ => \"other\"\n    }\n}\n",
    );
}

#[test]
fn a_range_pattern_covers_the_whole_signed_span() {
    // Both halves written out, so the only gap is the interior one — and the
    // witness is the value in it.
    let codes = check_codes(
        "fn f(n: Int) -> String {\n    match n {\n        -9223372036854775808..=9 => \"a\"\n        11..=9223372036854775807 => \"b\"\n    }\n}\n",
    );
    assert_eq!(codes, vec!["non-exhaustive"]);
    assert_clean(
        "fn f(n: Int) -> String {\n    match n {\n        -9223372036854775808..=9 => \"a\"\n        10..=9223372036854775807 => \"b\"\n    }\n}\n",
    );
}

/// A literal too large to be an `Int` is reported, not read as something else.
///
/// It used to become 0, so `99999999999999999999..=100` silently meant
/// `0..=100` and the program ran with a pattern nobody wrote.
#[test]
fn an_out_of_range_pattern_literal_is_reported_once() {
    // A lowering diagnostic, so both halves are collected here.
    let source = "fn f(n: Int) -> String {\n    match n {\n        99999999999999999999..=100 => \"low\"\n        _ => \"other\"\n    }\n}\n";
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    let checked = wizc::check::check_program(&[("main".to_string(), &lowered.module)], 0);
    let codes: Vec<String> = lowered
        .diagnostics
        .iter()
        .chain(
            checked
                .module_tables
                .iter()
                .flat_map(|t| t.diagnostics.iter()),
        )
        .map(|d| d.code.to_string())
        .collect();
    assert_eq!(
        codes,
        vec!["int-literal-range"],
        "and no complaint about arms that a marked pattern makes look wrong"
    );
}

// ---- literals ----

/// Literal ranges are decided during lowering, before anything is typed, so
/// these read the diagnostics [check_codes] insists are absent.
fn literal_codes(source: &str) -> Vec<String> {
    let lexed = lexer::lex(source);
    let parsed = parser::parse(source, &lexed);
    let lowered = wizc::lower::lower(source, &lexed, &parsed.tree);
    lexed
        .diagnostics
        .iter()
        .chain(parsed.diagnostics.iter())
        .chain(lowered.diagnostics.iter())
        .map(|d| d.code.to_string())
        .collect()
}

/// `Int.MIN` has one spelling and it has to work.
///
/// A negated literal was a negation applied to a magnitude, and the magnitude
/// of `Int.MIN` is one past `Int.MAX` — so the only value that needs this
/// spelling was refused as out of range. `pattern_ints` already carried the
/// sign into the parse, and the expression form now does too.
#[test]
fn the_smallest_int_can_be_written() {
    let smallest = "fn f() -> Int {\n    -9223372036854775808\n}\n";
    assert!(literal_codes(smallest).is_empty(), "{smallest}");
    assert_clean(smallest);
    assert_clean(
        "fn f(n: Int) -> Int {\n    match n {\n        -9223372036854775808 => 1\n        _ => 0\n    }\n}\n",
    );
    // One past it is out of range, in both positions.
    for source in [
        "fn f() -> Int {\n    -9223372036854775809\n}\n",
        "fn f() -> Int {\n    9223372036854775808\n}\n",
    ] {
        assert!(
            literal_codes(source).contains(&"int-literal-range".to_string()),
            "{source}"
        );
    }
}

/// spec/01: a literal outside what binary64 holds is an error, not an infinity
/// — and not a zero either.
///
/// Overflow was refused and underflow was not, so `1e-400` was read as `0.0`
/// with nothing said. That is the same mistake pointing the other way, and the
/// comment beside it already argued against it.
#[test]
fn a_float_literal_that_rounds_to_nothing_is_refused() {
    for source in ["1e-400", "1e400", "-1e-400"] {
        let program = format!("fn f() -> Float {{\n    {source}\n}}\n");
        assert!(
            literal_codes(&program).contains(&"float-literal-range".to_string()),
            "{program}"
        );
    }
    // The smallest subnormal is a number, and so is a zero that was written.
    for source in ["5e-324", "1e-320", "0.0", "0e10", "0.000", "-0.0"] {
        let program = format!("fn f() -> Float {{\n    {source}\n}}\n");
        assert!(literal_codes(&program).is_empty(), "{program}");
    }
}

/// A `\u{..}` escape that names no character is refused, rather than vanishing.
///
/// Only the digit count was checked, so a surrogate half or a value above the
/// last scalar lexed clean and was then dropped during lowering: `"\u{D800}"`
/// ran and printed nothing at all.
#[test]
fn an_escape_that_names_no_character_is_refused() {
    for escape in [r"\u{110000}", r"\u{D800}", r"\u{DFFF}", r"\u{FFFFFF}"] {
        let program = format!("fn f() -> String {{\n    \"[{escape}]\"\n}}\n");
        assert_eq!(
            literal_codes(&program),
            vec!["invalid-escape".to_string()],
            "{program}"
        );
    }
    // One mistake, one sentence: the brace the escape opened belongs to it, and
    // leaving it behind reported a stray brace as well.
    for escape in [r"\u{41x}", r"\u{}", r"\u{1234567}"] {
        let program = format!("fn f() -> String {{\n    \"[{escape}]\"\n}}\n");
        assert_eq!(
            literal_codes(&program),
            vec!["invalid-escape".to_string()],
            "{program}"
        );
    }
    for escape in [r"\u{41}", r"\u{1F600}", r"\u{10FFFF}", r"\u{0}"] {
        let program = format!("fn f() -> String {{\n    \"[{escape}]\"\n}}\n");
        assert!(literal_codes(&program).is_empty(), "{program}");
    }
}

/// A range the arms above cover only *between* them is still covered.
///
/// The matrix kept a range row only when it contained the range being tested,
/// so `0..=4` and `5..=9` together did not cover `0..=9` and a third arm
/// spelling it looked useful. The direction was safe — a false negative, never
/// a false `unreachable` — but it is the one the reader notices.
#[test]
fn a_range_covered_by_a_union_of_arms_is_unreachable() {
    assert_code(
        "fn f(n: Int) -> Int {
    match n {
        0..=4 => 1
        5..=9 => 2
        0..=9 => 3
        _ => 4
    }
}
",
        "unreachable-arm",
    );
    // Three arms, and the fourth still covered.
    assert_code(
        "fn f(n: Int) -> Int {
    match n {
        0..=2 => 1
        3..=5 => 2
        6..=9 => 3
        1..=8 => 4
        _ => 5
    }
}
",
        "unreachable-arm",
    );
    // A range that reaches past what is covered is not unreachable.
    assert_clean(
        "fn f(n: Int) -> Int {
    match n {
        0..=4 => 1
        5..=9 => 2
        3..=12 => 3
        _ => 4
    }
}
",
    );
    // And a guard never counts toward coverage.
    assert_clean(
        "fn f(n: Int) -> Int {
    match n {
        0..=4 if n > 2 => 1
        5..=9 => 2
        0..=9 => 3
        _ => 4
    }
}
",
    );
}

/// spec/01: a value you do not want is written `_`, and a name bound and never
/// mentioned is the same situation with a name attached.
///
/// A warning rather than an error, for the reason `???` is one: an unfinished
/// body is in progress, not broken. `unused-result` was strict about a
/// *discarded* value while a bound one went unremarked, which is the
/// inconsistency this closes.
#[test]
fn a_name_that_is_never_used_says_so() {
    for source in [
        "fn f() {\n    let unused = 5\n}\n",
        "fn f() {\n    var unused = 5\n}\n",
        "fn f() uses io {\n    for i in 0..3 {\n        print(\"x\")\n    }\n}\n",
        "fn f(o: Option<Int>) -> Int {\n    match o {\n        Some(n) => 1\n        None => 0\n    }\n}\n",
    ] {
        assert!(
            check_codes(source).contains(&"unused-binding".to_string()),
            "not reported: {source}"
        );
    }

    // Mentioning it at all is using it, including assigning to it: telling a
    // read from a write is a narrower question than this one asks.
    for source in [
        "fn f() -> Int {\n    let used = 5\n    used\n}\n",
        "fn f() {\n    var used = 5\n    used = 6\n}\n",
        "fn f() -> Int {\n    var used = 5\n    used += 1\n    used\n}\n",
        // `_` is the spelling for "I do not want this".
        "fn f() {\n    let _ = 5\n}\n",
        "fn f() uses io {\n    for _ in 0..3 {\n        print(\"x\")\n    }\n}\n",
        // A parameter is the caller's contract, not the body's choice.
        "fn f(unused: Int) -> Int {\n    1\n}\n",
        // And a closure's parameter is a parameter.
        "fn f(xs: List<Int>) -> List<Int> {\n    xs.map(fn(unused) { 0 })\n}\n",
    ] {
        assert!(
            !check_codes(source).contains(&"unused-binding".to_string()),
            "wrongly reported: {source}"
        );
    }
}

/// A `resource` binding is its own lifetime: it is closed when the scope it was
/// bound in ends, so a name never mentioned again is doing its whole job — and
/// `_` there would say discard it now, which is a different program.
#[test]
fn a_resource_bound_and_left_alone_is_not_unused() {
    // A `return` is a non-local exit, where cleanup is implicit — so this
    // closes `h` without ever naming it again, which is the whole point.
    assert_clean(
        "resource Handle {\n    name: String\n}\n\
         fn close(h: Handle) -> String {\n    match h {\n        Handle(name: n) => n\n    }\n}\n\
         fn f() -> Int {\n    let h = Handle(name: \"a\")\n    return 1\n}\n",
    );
}

/// Wizzy has no null, and edit distance has nothing near `null` to offer — so
/// the one thing the reader needs to hear is the one thing a spelling
/// suggestion cannot say.
#[test]
fn reaching_for_a_null_is_told_about_option() {
    for source in [
        "fn f() -> Option<Int> {\n    null\n}\n",
        "fn f() -> Option<Int> {\n    nil\n}\n",
        "fn f() -> Option<Int> {\n    undefined\n}\n",
        "fn f() {\n    var a = 1\n    a = NULL\n}\n",
    ] {
        assert!(
            check_messages(source)
                .iter()
                .any(|m| m.contains("an absent value is `None`")),
            "{source}: {:?}",
            check_messages(source)
        );
    }
}

/// The format-spec matrix, which had no test of its own until it was found to
/// be holding two defects: `{n:,x}` grouped hex digits into threes, and one
/// wrong spec drew one diagnostic per rule it broke.
#[test]
fn a_format_spec_must_suit_its_type() {
    for (spec, why) in [
        ("{n:,x}", "`,` on hex"),
        ("{n:,X}", "`,` on upper hex"),
        ("{n:,b}", "`,` on binary"),
        ("{f:,e}", "`,` on an exponent"),
        ("{n:.1}", "precision on an Int"),
        ("{n:e}", "an exponent on an Int"),
        ("{n:%}", "a percentage of an Int"),
        ("{f:x}", "hex of a Float"),
        ("{s:,}", "a separator on a String"),
        ("{s:+}", "a sign on a String"),
        ("{s:08}", "zero-padding a String"),
        ("{b:x}", "hex of a Bool"),
    ] {
        let source = format!(
            "fn f(n: Int, f: Float, s: String, b: Bool) -> String {{\n    \"{spec}\"\n}}\n"
        );
        let codes = check_codes(&source);
        assert_eq!(codes, vec!["bad-format-for-type"], "{why}: {spec}");
    }

    // And every combination that does suit its type stays clean.
    for spec in [
        "{n:,}", "{n:+}", "{n:08}", "{n:x}", "{n:X}", "{n:b}", "{n:>10}", "{n:^10}", "{n:+,}",
        "{f:.2}", "{f:,.2}", "{f:e}", "{f:.1%}", "{f:08.2}", "{f:+.2}", "{s:<5}", "{s:>5}",
        "{s:^5}", "{b:>6}",
    ] {
        let source = format!(
            "fn f(n: Int, f: Float, s: String, b: Bool) -> String {{\n    \"{spec}\"\n}}\n"
        );
        assert_clean(&source);
    }
}

/// A range outside a `for` header or an index says so.
///
/// `..` was read only in those two places, so writing one anywhere else drew
/// whatever the generic parser happened to say next — `let r = 1..5` was
/// "expected a newline", `f(1..5)` was "expected `)`", and `if 1..5 {` was
/// four errors, none of which mentioned ranges. `range-position` existed and
/// said the right thing, and nothing could reach it. `..` is an expression
/// operator now, so the parser reads what was written (ADR-0029) and the
/// checker is the one that decides where a range may stand.
#[test]
fn a_range_where_one_cannot_go_says_so() {
    for source in [
        "fn f() {\n    let r = 1..5\n    let _ = r\n}\n",
        "fn g(n: Int) -> Int {\n    n\n}\nfn f() {\n    let _ = g(1..5)\n}\n",
        "fn f() {\n    let _ = [1..5]\n}\n",
        "fn f() -> Int {\n    return 1..5\n}\n",
    ] {
        assert_eq!(check_codes(source), vec!["range-position"], "{source}");
    }
    // And the two places one may stand still parse, bounds and all.
    assert_clean(
        "fn f(a: Int, b: Int) {\n    let xs = [1, 2, 3, 4, 5, 6]\n    let _ = xs[a + 1..b * 2]\n    for _ in a..=b {\n        let _ = 1\n    }\n}\n",
    );
}

/// `pub` means nothing if a public signature can hand out a private type.
///
/// `pub fn make() -> Closed` used to be accepted, and the importing module —
/// refused the name `Closed` — could hold one and read every field of it.
/// Privacy a single public function undoes is not privacy.
#[test]
fn a_public_signature_cannot_name_a_private_type() {
    let private = "struct Closed {\n    a: Int\n}\nenum Hidden {\n    A\n}\n";
    for surface in [
        "pub fn make() -> Closed {\n    Closed(a: 1)\n}\n",
        "pub fn takes(c: Closed) -> Int {\n    c.a\n}\n",
        "pub fn listy() -> List<Closed> {\n    []\n}\n",
        "pub fn mapped() -> Map<String, Closed> {\n    [:]\n}\n",
        "pub struct Holder {\n    inner: Closed\n}\n",
        "pub enum Wraps {\n    One(Hidden)\n}\n",
    ] {
        let source = format!("{private}{surface}");
        assert_code(&source, "private-in-public");
    }
    // A private item may name a private type, and a public one may name a
    // public type.
    assert_clean(&format!(
        "{private}fn inside() -> Closed {{\n    Closed(a: 1)\n}}\n\
         pub struct Open {{\n    a: Int\n}}\n\
         pub fn fine(o: Open) -> Open {{\n    o\n}}\n"
    ));
}
