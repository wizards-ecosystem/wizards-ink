# Wizzy v0.1 Spec, 6. Pattern Matching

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
| Range | `1..=9`, `-9..=-1` | an `Int` in the range |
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
`binding.Enum.Variant`; `import geometry.Shape as Shape` instead places `Shape` in scope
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

Unreachable arms (already fully covered above) are compile errors rather than warnings, because dead
patterns are bugs.

## `if let` and `while let`: deliberately absent

v0.1 has neither form. `while` takes exactly one `Bool` condition
([spec/04](04-expressions-and-control-flow.md)); it does not add a pattern-driven mismatch
rule. `match` with a `_` arm covers the need. Sugar is added only if the example corpus
shows it earning its complexity (see [CONTRIBUTING.md](../../CONTRIBUTING.md) rule 4).
