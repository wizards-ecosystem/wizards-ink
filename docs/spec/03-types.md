# Wizzy v0.1 Spec — 3. Types

Decisions: [ADR-0012 (generics in v0.1)](../decisions/0012-generics-in-v01.md),
[ADR-0013 (numerics)](../decisions/0013-numeric-semantics.md),
[ADR-0015 (object model)](../decisions/0015-object-model.md).

## Built-in scalar types

| Type | Definition |
| --- | --- |
| `Int` | 64-bit signed integer. **Overflow traps (panics) in every build mode.** Division or modulo by zero traps. Division truncates toward zero; `%` takes the dividend's sign (`-7 / 2 == -3`, `-7 % 2 == -1`). |
| `Float` | IEEE 754 binary64. Follows IEEE semantics (`1.0 / 0.0` is `inf`, `0.0 / 0.0` is NaN). |
| `Bool` | `true` / `false`. Conditions must be `Bool` — no truthiness. |
| `String` | Immutable UTF-8 text with value semantics. Always interpolating ([chapter 8](08-strings.md)). |

There is no implicit numeric conversion: `Int` and `Float` never mix silently
(`1 + 2.0` is a compile error; write `Float(1) + 2.0` or `1 + Int(2.0)`). Sized and
unsigned integer types (`Int32`, `UInt`, …) are deferred to the FFI milestone and do not
exist in v0.1.

## No null

No reference is implicitly nullable. Absence is `Option<T>`, failure is `Result<T, E>` —
both ordinary enums (below).

## Structs

```wzi
struct User {
    id: Int
    name: String
}

let u = User { id: 1, name: "Ada" }
print(u.name)
```

Field access is `.`; construction names every field (no positional construction in v0.1).
Structs are values ([chapter 2](02-bindings-and-mutation.md)).

## Enums (sum types)

```wzi
enum Shape {
    Circle(Float)
    Rect(Float, Float)
    Empty
}

let s = Shape.Circle(2.0)
```

Variants may carry positional payloads or none. Construction is `EnumName.Variant(...)`;
inside a `match`, bare variant names are allowed in patterns ([chapter 6](06-pattern-matching.md)).

## Generics (restricted)

Structs, enums, and functions may take type parameters. v0.1 generics have **no bounds**
— a type parameter supports only what every type supports (being moved, copied,
matched, stored). Bounds arrive with traits in v0.2.

```wzi
struct Pair<A, B> {
    first: A
    second: B
}

fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
    Pair { first: p.second, second: p.first }
}
```

Type arguments are inferred at use sites; explicit annotation is via the type position
(`let p: Pair<Int, String> = ...`).

## `Option` and `Result`

Defined in the prelude as ordinary generic enums — not compiler magic:

```wzi
enum Option<T> {
    Some(T)
    None
}

enum Result<T, E> {
    Ok(T)
    Err(E)
}
```

The prelude re-exports `Some`, `None`, `Ok`, `Err` unqualified. See
[chapter 7](07-errors.md) for `try`.

## Collections

- `List<T>` — growable array, value semantics. Literal: `[1, 2, 3]`; empty `[]` (needs
  an inferable or annotated element type). Indexing `xs[i]` traps on out-of-bounds, and
  `xs[i] = v` assigns in place (list must be `var`; traps on out-of-bounds);
  `xs.get(i)` returns `Option<T>`. Core methods: `push`, `pop` (→ `Option<T>`), `len`,
  `contains`, `map`, `filter`.
- `Map<K, V>` — hash map, value semantics. Literal: `["a": 1, "b": 2]`; empty `[:]`.
  `m[k]` returns `Option<V>`; `m[k] = v` inserts/updates (map must be `var`). Core
  methods: `len`, `contains_key`, `remove`, `keys`, `values`.

Map keys in v0.1 are limited to `Int`, `String`, and `Bool` (general keys need traits).

## Object model

Wizzy's object model is **structs + enums (+ traits from v0.2)**. There are no classes and
no inheritance; composition and traits carry that weight. This is settled
([ADR-0015](../decisions/0015-object-model.md)) — not revisited per-version.
