# Wizzy v0.1 Spec, 6. Pattern Matching

This chapter defines `match`, the pattern forms, guards, exhaustiveness, and `if let` and
`while let`.

## `match`

Arms are `pattern => expression`, or `pattern => { block }` where an arm needs several
steps, separated by newlines or commas. `match` is an expression; all arm results must
share one type (or all be used for effect).

```wzi
match response {
    Ok(data) => process(data)
    Err(error) => recover(error)
}
```

A `return`, `break` or `continue` is an expression of type `Never`
([ADR-0045](../decisions/0045-never-expressions.md)), so an arm holding one needs no
block and unifies with whatever the other arms produce:

```wzi
match found {
    Some(n) => return Ok(n)
    None => Err("nothing")
}
```

## Patterns

| Pattern | Example | Matches |
| --- | --- | --- |
| Literal | `0`, `-5`, `"yes"`, `true` | that exact value |
| Range | `1..=9`, `-9..=-1` | an integer in the range, of the scrutinee's integer type |
| Binding | `n` | anything; binds it (immutably) |
| Wildcard | `_` | anything; binds nothing |
| Variant | `Some(x)`, `Shape.Rect(w, h)`, `None` | that variant, destructuring payloads |
| Labeled variant | `NotFound(path)`, `InvalidConfig(reason: r, ..)` | that variant, destructuring fields as a struct pattern does |
| Struct | `User(id, name)`, `User(id: n, ..)` | destructures fields: `field: pattern`, bare `field` is shorthand for `field: field`, `..` ignores the rest |
| Tuple | `(a, b)` | destructures a tuple |
| Or | `0 \| 1 \| 2` | any alternative (alternatives must bind identical names) |

Bare uppercase variants resolve against enums declared in the current module, enums
explicitly imported by type name, and the prelude. When two such enums declare the same
name, the pattern is ambiguous and must be qualified; a scrutinee type does not silently
choose between them. An enum reached through a module import uses
`binding.Enum.Variant`; `import geometry.Shape` instead places `Shape` in scope
and makes its variants bare candidates. Thus `Circle(r)` may match a local or type-imported
`Shape.Circle`, and `Shape.Circle(r)` always names it explicitly.

A struct pattern is written with the same parentheses as a call-syntax constructor
([ADR-0017](../decisions/0017-call-syntax-constructors.md)) and is **not** the same
shape. A constructor supplies every field and either writes its label or uses the
bare-name shorthand `field` for `field: field`; leaving one out is
`error[missing-fields]`. A pattern is selecting, so it also takes bare-name shorthand and
may use `..`:

```wzi no-parse
let u = User(id: 1, name)            // construction: every field, label or shorthand

match u {
    User(id, name) => ...            // pattern: positional shorthand
    User(name: n, ..) => ...         // pattern: one field by label, rest ignored
}
```

A labeled variant's pattern takes the same labels, shorthand, and terminal `..` as a
struct pattern. A positional variant's pattern lists every payload in order and takes no
labels (`label-in-variant`) and no `..` (`rest-in-variant`).

A variant or struct pattern needs the value's type to be known already. Over a closure parameter
that nothing has given a type yet, it is refused (`pattern-type`); annotate the parameter. A struct
pattern's message is `` `Point(...)` matches `Point`, but the value's type is not known here ``, and
a variant pattern's is `` `Color.Red` matches `Color`, but the value's type is not known here ``. A
literal pattern is accepted there, because the literal gives the parameter its type.

## Guards

```wzi
match n {
    x if x < 0 => "negative"
    0 => "zero"
    _ => "positive"
}
```

## Exhaustiveness

`match` must cover every possible value of the scrutinee's type; a non-exhaustive match
is a **compile error** that names one missing case as an example, or `_` for a type whose
values the checker does not enumerate (`String`, `Float`, an opaque type from another module):

```text
error[non-exhaustive]: this match is missing cases, for example: Empty
 --> shapes.wzi:3:5
3 |     match shape {
  |     ^^^^^^^^^^^^^
```

Guarded arms don't count toward exhaustiveness (the compiler can't evaluate guards).

Exhaustiveness looks at patterns, not at whether a type has values. An empty `enum`, or a `Never`
inside a tuple, is matched by an arm like any other: the first `_` or `Ok(_)` over it is reachable and a second
is not, and `Err(_)` alone on a `Result<Empty, E>` still reports `Ok(_)` as missing. The one exception is a
scrutinee that is itself `Never`, such as `match return { ... }`: its arms are not checked at all.

A `match` with no arms is refused (`empty-match`), whatever the scrutinee: `match e {}` over a type with no
values is refused too, and is written with an arm.

Unreachable arms (already fully covered above) are compile errors rather than warnings, because dead
patterns are bugs.

## `if let` and `while let`

`if let PAT = EXPR { } else { }` runs its first block when the pattern matches the value
of `EXPR`, with the pattern's bindings in scope there and nowhere else, and its `else`
when the pattern does not match
([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)). It is
`match EXPR { PAT => { ... } _ => { ... } }` written for the one case that matters, and
it follows the rules of an `if`: the `else` is optional, an `if let` without `else`
produces no value, both branches of one with `else` have the same type, and `else if` and
`else if let` chain in any order.

```wzi
fn describe(found: Int?) -> String {
    if let Some(n) = found { "found {n}" } else { "missing" }
}
```

`while let PAT = EXPR { }` evaluates `EXPR` before every pass and runs the body while the
pattern matches, then ends the loop. It is the `while` loop with a pattern in place of a
`Bool` ([spec/04](04-expressions-and-control-flow.md)): `break` leaves it, `continue`
evaluates `EXPR` again, and cleanup and cancellation apply exactly as in any loop.

```wzi
fn drain(queue: inout List<Int>) -> Int {
    var total = 0
    while let Some(top) = queue.pop() {
        total += top
    }
    total
}
```

`EXPR` is evaluated once per test. The pattern takes the value as a `match` arm does, so a
resource it binds moves into the body ([chapter 12](12-resources.md)). The pattern must be
refutable: one that matches every value of the type, such as a plain name, a tuple, or a
struct, is the compile error `irrefutable-let-pattern`, because the test could never fail.
`match` remains the construct that must cover every case; `if let` and `while let` never
report `non-exhaustive`.
