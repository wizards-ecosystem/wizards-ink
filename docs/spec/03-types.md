# Wizzy v0.1 Spec — 3. Types

Decisions: [ADR-0012 (generics in v0.1)](../decisions/0012-generics-in-v01.md),
[ADR-0013 (numerics)](../decisions/0013-numeric-semantics.md),
[ADR-0015 (object model)](../decisions/0015-object-model.md).

## Built-in scalar types

| Type | Definition |
| --- | --- |
| `Int` | 64-bit signed integer. **Overflow traps (panics) in every build mode.** Division or modulo by zero traps. Division truncates toward zero; `%` takes the dividend's sign (`-7 / 2 == -3`, `-7 % 2 == -1`). |
| `Float` | IEEE 754 binary64. Follows IEEE semantics (`1.0 / 0.0` is `inf`, `0.0 / 0.0` is NaN). Every NaN-producing operation yields the **canonical NaN** (Wasm deterministic profile) on every backend, so float behavior is bit-identical everywhere. `==` is IEEE (`NaN != NaN`, `-0.0 == 0.0`); ordering for `sort` uses IEEE totalOrder so sorting is always total and deterministic. Float is excluded from map keys. |
| `Bool` | `true` / `false`. Conditions must be `Bool` — no truthiness. |
| `String` | Immutable UTF-8 text with value semantics. Always interpolating ([chapter 8](08-strings.md)). |

There is no implicit numeric conversion: `Int` and `Float` never mix silently
(`1 + 2.0` is a compile error; write `Float(1) + 2.0` or `1 + Int(2.0)`). Sized and
unsigned integer types (`Int32`, `UInt`, …) are deferred to the FFI milestone and do not
exist in v0.1.

Because they never mix, they never *print* alike either: a `Float` always shows a decimal
point or an exponent, so `"{2.0}"` is `2.0` and never `2`. The non-finite values are
`inf`, `-inf` and `NaN`, and a magnitude too large or small to write plainly takes an
exponent (`1e300`) rather than three hundred digits. A format spec overrides all of this —
`"{2.0:.0}"` is `2`, because that is what it asked for.

```wzi
print("{2.0} {-0.0} {1.0 / 3.0} {1e300}")    // 2.0 -0.0 0.3333333333333333 1e300
print("{2.0:.0} {2.0:.2}")                   // 2 2.00
```

## No null

No reference is implicitly nullable. Absence is `Option<T>`, failure is `Result<T, E>` —
both ordinary enums (below).

## Structs

```wzi
struct User {
    id: Int
    name: String
}

let u = User(id: 1, name: "Ada")
print(u.name)
```

Construction is **labeled call syntax** ([ADR-0017](../decisions/0017-call-syntax-constructors.md)):
every field is named, labels must match field names, and the constructor is an ordinary
function value (`xs.map(Wrap)` works). Declarations keep braces; braces in expressions
mean exactly one thing — blocks — so `if p { }` is never ambiguous. Field access is `.`.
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

## Recursive types

A type may refer to itself, as long as the recursion can stop:

```wzi
struct Tree {
    value: Int
    kids: List<Tree>
}

enum Chain {
    End
    Link(Int, Chain)
}
```

`List`, `Map`, `Option` and a variant with no recursive payload all give the
recursion somewhere to bottom out. A type that leads back to itself with no way
out holds no values at all, and is rejected where it is declared
(`unconstructible-type`):

```wzi
struct Node {
    next: Node        // building a Node needs a Node
}

enum Loop {
    More(Loop)        // every variant needs a Loop
    Also(Loop)
}
```

This is a question about values, not about size: every struct and enum is one
pointer wide whatever it holds. A generic wrapper carries the recursion like any
other field, so `struct A { b: Box<A> }` is rejected when `Box<T>` holds a `T`,
and accepted when it can be empty.

An uninhabited type that does *not* recurse — an empty `enum`, or a struct
holding one — is a deliberate thing and is left alone.

## Generics (restricted)

Structs, enums, and functions may take type parameters. An **unbounded** parameter
supports only what every type supports (being moved, copied, matched, stored); a bound
asks for more: `<T: Ord>`, `<K: Hash, V>`, `<T: Show + Eq>` ([chapter 10](10-traits.md)).

```wzi
struct Pair<A, B> {
    first: A
    second: B
}

fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
    Pair(first: p.second, second: p.first)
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

Two operators make `Option` pleasant everywhere
([ADR-0022](../decisions/0022-shortcuts.md)):

```wzi
let n = counts[word] ?? 0                 // ?? : unwrap Some, or evaluate the default
let name = user?.nickname ?? "anonymous"  // ?. : None short-circuits the chain
let len = maybe_line?.trim()?.len()       // Option<Int>; UFCS works through ?.
```

`a ?? b` requires `a: Option<T>` and `b: T`, yields `T`, and evaluates `b` only when
needed. `expr?.f(...)` requires `expr: Option<T>` and yields `Option` of the result;
when the accessed member is itself an `Option` (like `nickname` above), the chain
**flattens** — Swift's rule — so `?.` never produces `Option<Option<T>>`. Neither
operator works on `Result` — failure handling belongs to `try`
([chapter 7](07-errors.md)).

## Collections

- `List<T>` — growable array (a "vector" in C++/Rust terms), value semantics — and
  Wizzy's **only** sequence type: fixed-size arrays are deferred to the native/FFI
  milestone as an optimization concern ([ADR-0022](../decisions/0022-shortcuts.md)).
  Literal: `[1, 2, 3]`; empty `[]` (needs
  an inferable or annotated element type). Indexing `xs[i]` traps on out-of-bounds, and
  `xs[i] = v` assigns in place (list must be `var`; traps on out-of-bounds);
  `xs.get(i)` returns `Option<T>`. Core functions (dot-callable via UFCS): `push`, `pop`
  (→ `Option<T>`), `len`, `contains`, `map`, `filter`, `swap(i, j)`, `sort()` (on
  `List<T: Ord>`), and on `List<String>`: `join(sep)`.
- **Slices**: `xs[a..b]` (and `s[a..b]` on `String`) is a **value** that shares the
  underlying buffer — taking a slice is O(1) (a reference-count bump), and mutating a
  shared slice copies-on-write like any value. Write-back is `xs[a..b] = seg` or an
  inout path (`reverse(&xs[2..8])`). A slice that outlives its source simply keeps the
  buffer alive; there are no dangling views and no lifetime annotations.
- `Map<K, V>` — hash map, value semantics. Literal: `["a": 1, "b": 2]`; empty `[:]`.
  `m[k]` returns `Option<V>`; `m[k] = v` inserts/updates (map must be `var`). Core
  methods: `len`, `contains_key`, `remove`, `keys`, `values`.
  **Iteration order is insertion order, guaranteed on every backend**: updating an
  existing key keeps its position; removing and reinserting moves it to the end. (The
  only order that is identical across interpreter/VM/Wasm/native by construction and
  reproducible in tests — [research](../research/runtime.md).)

Map keys are any type with a derived `Hash` ([chapter 10](10-traits.md)) — scalars,
tuples, lists, structs, enums, and maps of them. That mechanically excludes `Float` and
anything containing one: hashing needs an equivalence relation, and IEEE equality is not
one.

## Concurrency handles

`Task<T>` is what `spawn` returns and `Channel<T>` is what `channel(capacity)` returns
([chapter 11](11-concurrency.md)). Both are ordinary values — they can be bound, passed,
and collected in a `List` — and both have **none** of the derived traits, so neither can
be interpolated, compared, ordered, or used as a map key.

`Channel<T>` is the one construct in the language with reference semantics, and that is
its entire purpose: it is how two green threads share anything at all. Everything else
that crosses a task boundary crosses as a value.

## Object model

Wizzy's object model is **structs + enums (+ traits from v0.2)**. There are no classes and
no inheritance; composition and traits carry that weight. This is settled
([ADR-0015](../decisions/0015-object-model.md)) — not revisited per-version.
