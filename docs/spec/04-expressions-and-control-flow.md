# Wizzy v0.1 Spec — 4. Expressions and Control Flow

Wizzy is expression-oriented: `if`, `match`, and blocks are expressions. Loops are
statements.

## Blocks

A block `{ ... }` evaluates its statements in order; its value is the value of its final
expression, or the unit value `()` if it ends with a statement.

```wzi
let y = {
    let base = expensive()
    base * 2           // block's value
}
```

## Function bodies and `return`

A function body is a block; its final expression is the return value. `return expr`
(or bare `return` for unit) exits early.

```wzi
fn classify(n: Int) -> String {
    if n == 0 {
        return "zero"
    }
    if n > 0 { "positive" } else { "negative" }
}
```

## `if` / `else`

```wzi
if score > 90 {
    print("great")
} else if score > 50 {
    print("ok")
} else {
    print("try again")
}
```

As an expression, both branches are required and must have the same type:

```wzi
let label = if x >= 0 { "pos" } else { "neg" }
```

Braces are always required; the condition takes no parentheses; the condition must be
`Bool`.

## `match`

`match` is an expression; see [chapter 6](06-pattern-matching.md) for patterns and
exhaustiveness.

```wzi
let area = match shape {
    Circle(r) => 3.14159265 * r * r
    Rect(w, h) => w * h
    Empty => 0.0
}
```

## Loops

```wzi
var i = 0
while i < 10 {
    print("{i}")
    i += 1
}

for user in users {
    print(user.name)
}

for i in 0..10 {       // range: 0,1,...,9 (end-exclusive). `..=` is end-inclusive.
    print("{i}")
}
```

`for x in e` iterates a `List<T>` (binding each element by value), a range, or a
`Map<K, V>` (binding `(key, value)` — see tuple note below). Loops evaluate to `()`.
`break`/`continue` are reserved words but **not in v0.1** — restructure with `while` +
conditions or early `return`.

## Ranges

`a..b` (exclusive) and `a..=b` (inclusive) over `Int`, usable in `for` and in `match`
range patterns. Ranges are not first-class values in v0.1 — they appear only in those two
positions.

## Tuples

Fixed-size anonymous products: `(1, "a")`, type `(Int, String)`, accessed by
destructuring only (`let (n, s) = pair`) — no `.0`/`.1` field syntax in v0.1. Tuples exist
mainly to serve multiple returns and map iteration.

## Operator precedence (high → low)

```
.  ()  []                 access, call, index
!  -                      unary
*  /  %
+  -
== != < <= > >=
&&
||
```

Comparison operators do not chain (`a < b < c` is a compile error).
