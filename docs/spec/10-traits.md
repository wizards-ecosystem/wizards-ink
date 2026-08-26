# Wizzy Spec — 10. Traits (v0.2)

Decisions: [ADR-0024](../decisions/0024-derived-traits.md),
[ADR-0058](../decisions/0058-float-is-total.md), and
[ADR-0067](../decisions/0067-set-and-deque.md).

Wizzy has four traits. Nobody writes them, nobody implements them, and there is no
`trait` or `impl` keyword: they are **derived structurally** by the compiler, and their
only surface syntax is a **bound** on a type parameter.

| Trait | What it buys | Written as |
| --- | --- | --- |
| `Show` | a text form, so `{x}` can interpolate it | `<T: Show>` |
| `Eq` | structural `==` and `!=` | `<T: Eq>` |
| `Ord` | `< <= > >=`, and `sort` | `<T: Ord>` |
| `Hash` | being a map key or set element | `<K: Hash>` |

## Derivation is structural

A type has a trait exactly when everything it is built from has it.

| Type | `Show` | `Eq` | `Ord` | `Hash` |
| --- | --- | --- | --- | --- |
| `Int`, `String`, `Bool` | ✓ | ✓ | ✓ | ✓ |
| `Float` | ✓ | ✓ | ✓ | **✗** |
| `fn(...) -> T` | ✗ | ✗ | ✗ | ✗ |
| `Map<K, V>` | as `K`, `V` | as `K`, `V` | **✗** | as `K`, `V` |
| `Set<T>` | as `T` | as `T` | **✗** | as `T` |
| tuple, `List<T>`, `Deque<T>`, struct, enum | as its parts | as its parts | as its parts | as its parts |

`Float` is ordered but never hashable. Every Float is finite, so IEEE **totalOrder** gives
sorting one total, deterministic answer, including `-0.0` below `+0.0`. The no-`Hash`
boundary from ADR-0024 remains deliberately conservative: numerical equality is not an
application's key identity, so code must choose and normalize an `Int` or `String` key
explicitly. A `Float` anywhere inside a type rules that type out as a map key.

Enums order by **variant declaration order**, then by payload: in
`enum Option<T> { Some(T) None }`, every `Some` sorts before `None`. Structs order field
by field, in declaration order. Maps and sets have no `Ord`: their equality ignores
insertion order, so presenting that observable iteration order as value order would be a
lie. Deques compare lexicographically from front to back, like lists.

## Bounds

```wzi
fn largest<T: Ord>(xs: List<T>, fallback: T) -> T {
    var best = fallback
    for x in xs {
        if x > best {
            best = x
        }
    }
    best
}

fn tally<K: Hash>(keys: List<K>) -> Map<K, Int> {
    var out = Map<K, Int>()
    for k in keys {
        out[k] = (out[k] ?? 0) + 1
    }
    out
}

struct Keyed<K: Hash, V> {
    key: K
    value: V
}
```

- Several bounds are joined with `+`: `<T: Show + Ord>`.
- `Ord` and `Hash` each **imply** `Eq`, so `T: Ord` never needs `+ Eq`.
- An unbounded parameter still supports only what every type supports
  ([chapter 3](03-types.md)) — it can be moved, copied, stored and matched, and nothing
  else.
- `Map<K, V>` carries a built-in `K: Hash`, so the error lands on the type
  (`Map<Float, Int>`), not on a lookup deep inside a body.
- `Set<T>` likewise carries `T: Hash`, so `Set<Float>` and `Set<T>` in an unbounded
  generic signature are rejected at the type.

Bounds are checked wherever a generic is used, against the resolved type arguments:

```text
error: `Map<String, Int>` must be ordered here — `largest` needs it — but `Map<String, Int>` does not
```

## `sort`

`sort` is an `inout` prelude function on `List<T: Ord>`, dot-callable like any other
([chapter 5](05-functions.md)):

```wzi
var scores = [42, 7, 99]
scores.sort()              // [7, 42, 99]
```

## User-defined traits

There are none yet, and when they arrive they will not be `trait`/`impl` blocks — Wizzy
has no methods to attach an impl to. The shape is a named set of function signatures
satisfied **structurally**, the same way `x.draw()` already resolves to an in-scope
`draw` whose first parameter fits. Nothing is built until the example corpus contains a
program the four derived traits cannot express
([ADR-0024](../decisions/0024-derived-traits.md), [ADR-0016](../decisions/0016-corpus-split-and-gates.md)).
