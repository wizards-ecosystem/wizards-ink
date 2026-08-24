# Wizzy v0.1 Spec — 5. Functions

## Declaration

```wzi
fn distance(a: Point, b: Point) -> Float {
    let dx = b.x - a.x
    let dy = b.y - a.y
    sqrt(dx * dx + dy * dy)
}
```

- Parameter types are always written (inference is local to bodies, not signatures —
  signatures are contracts, for humans and tools alike).
- `-> Type` is omitted for unit-returning functions.
- Arguments are passed positionally in v0.1 (named arguments are a candidate for a later
  version, evaluated against the vision criteria).
- Parameters are immutable inside the body unless declared `inout`
  ([chapter 2](02-bindings-and-mutation.md)).

## `inout` parameters

```wzi
fn push_twice(list: inout List<Int>, x: Int) {
    list.push(x)
    list.push(x)
}

var xs = [1]
push_twice(&xs, 7)     // xs == [1, 7, 7]
```

## First-class functions

Functions are values with types written `fn(ParamTypes) -> Ret`:

```wzi
fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int {
    f(f(x))
}

fn double(n: Int) -> Int { n * 2 }

let y = apply_twice(double, 5)     // 20
```

Anonymous functions (closures) use the same keyword, capture by value, and infer their
parameter types when the context provides them:

```wzi
let inc = fn(n: Int) -> Int { n + 1 }
let evens = numbers.filter(fn(n) { n % 2 == 0 })
```

Closures capture immutable copies of the variables they mention (value semantics —
capturing can never create shared mutation). A closure that needs to accumulate state
returns values instead.

## Effect clauses (`uses`) — parsed, not yet enforced

A signature may carry an effect clause:

```wzi
fn read_config(path: String) -> Result<Config, fs.Error>
    uses fs.read
{ ... }
```

The v0.1 grammar accepts `uses` clauses so the corpus and all documentation are written
in final form, but v0.1 does **not** check them. Enforcement — machine-maintained
"Dial 3" effects, where every effectful function's clause is compiler-verified and
auto-fixable, and a bare signature is a proof of purity — lands in v0.2. Semantics:
[design/effects.md](../design/effects.md), decision:
[ADR-0008](../decisions/0008-effects-dial-3.md).

## Entry point

`fn main()` (unit return, no parameters in v0.1). Command-line arguments come from
`std.env` ([chapter 9](09-modules.md)). In v0.3+, `main` is also where the root capability
arrives ([design/authority.md](../design/authority.md)).
