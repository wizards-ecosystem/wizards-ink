# Wizzy v0.1 Spec — 6. Pattern Matching

## `match`

```wzi
match response {
    Ok(data) => process(data)
    Err(error) => recover(error)
}
```

Arms are `pattern => expression` (or `pattern => { block }`, which is what a `return`,
a `break` or a `continue` needs, since those are statements), separated by newlines or
commas. `match` is an expression; all arm results must share one type (or all be
statements used for effect).

## Patterns

| Pattern | Example | Matches |
| --- | --- | --- |
| Literal | `0`, `-5`, `"yes"`, `true` | that exact value |
| Range | `1..=9`, `-9..=-1` | an `Int` in the range |
| Binding | `n` | anything; binds it (immutably) |
| Wildcard | `_` | anything; binds nothing |
| Variant | `Some(x)`, `Shape.Rect(w, h)`, `None` | that variant, destructuring payloads |
| Struct | `User(id, name)`, `User(id: n, ..)` | destructures fields; mirrors call-syntax construction ([ADR-0017](../decisions/0017-call-syntax-constructors.md)): `field: pattern`, bare `field` is shorthand for `field: field`, `..` ignores the rest |
| Tuple | `(a, b)` | destructures a tuple |
| Or | `0 \| 1 \| 2` | any alternative (alternatives must bind identical names) |

Variant patterns may use the bare variant name when the scrutinee's type makes it
unambiguous (`Circle(r)` inside a `match` on `Shape`); the qualified form
(`Shape.Circle(r)`) always works.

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
is a **compile error** that names the missing cases:

```text
error: match on Shape is missing cases
   4 │ match shape {
     │       ^^^^^
missing: Empty
help: add `Empty => ...` or a `_ =>` arm
```

Guarded arms don't count toward exhaustiveness (the compiler can't evaluate guards).

Unreachable arms (already fully covered above) are compile errors, not warnings — dead
patterns are bugs.

## `if let` — deliberately absent

v0.1 has no `if let` sugar (and no `while let` — there is no `while`,
[spec/04](04-expressions-and-control-flow.md)). `match` with a `_` arm covers the need;
sugar is added only if the example corpus shows it earning its complexity (see
[CONTRIBUTING.md](../../CONTRIBUTING.md) rule 4).
