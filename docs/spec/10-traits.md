# Wizzy Spec, 10. Traits (v0.2)

Decisions: [ADR-0024](../decisions/0024-derived-traits.md),
[ADR-0058](../decisions/0058-float-is-total.md),
[ADR-0067](../decisions/0067-set-and-deque.md),
[ADR-0069](../decisions/0069-float-order-agrees-with-equality.md),
[ADR-0071](../decisions/0071-identity-payloads-require-data.md),
[ADR-0077](../decisions/0077-ordering-keys-are-evaluated-before-mutation.md), and
[ADR-0082](../decisions/0082-linearity-is-structural.md).

Wizzy has six traits. Nobody implements them, and there is no
`trait` or `impl` keyword: they are **derived structurally** by the compiler, and their
only surface syntax is a **bound** on a type parameter.

| Trait | What it buys | Written as |
| --- | --- | --- |
| `Show` | a text form, so `{x}` can interpolate it | `<T: Show>` |
| `Eq` | structural `==` and `!=` | `<T: Eq>` |
| `Ord` | `< <= > >=`, `sort`, and ordering keys | `<T: Ord>` |
| `Hash` | being a map key or set element | `<K: Hash>` |
| `Data` | crossing into an identity-owned message or result | `<T: Data>` |
| `Copy` | duplicating a value rather than moving it | `<T: Copy>` |

## Derivation is structural

A type has a trait exactly when everything it is built from has it.

| Type | `Show` | `Eq` | `Ord` | `Hash` | `Data` | `Copy` |
| --- | --- | --- | --- | --- | --- | --- |
| `Int`, `String`, `Bool` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Range` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Float` | ✓ | ✓ | ✓ | **✗** | ✓ | ✓ |
| `fn(...) -> T` | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| `Task<T>`, `Channel<T>` | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| resource | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| opaque non-resource | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| `Map<K, V>` | as `K`, `V` | as `K`, `V` | **✗** | as `K`, `V` | as `K`, `V` | as `K`, `V` |
| `Set<T>` | as `T` | as `T` | **✗** | as `T` | as `T` | as `T` |
| `Heap<T>` | as `T` | as `T` | **✗** | **✗** | as `T` | as `T` |
| tuple, `List<T>`, `Deque<T>`, ordinary struct, enum | as its parts | as its parts | as its parts | as its parts | as its parts | as its parts |
| `Desc<T>` | as `T` | as `T` | reverse of `T` | as `T` | as `T` | as `T` |

`Float` is ordered but never hashable. Every Float is finite, so its numeric order is
total. The two signed zeros are equal and compare equal, while `Show` preserves their
sign; stable sorting therefore retains their input order. The no-`Hash` boundary from
ADR-0024 remains deliberately conservative: numerical equality is not an application's
key identity, so code must choose and normalize an `Int` or `String` key explicitly. A
`Float` anywhere inside a type rules that type out as a map key.

Enums order by **variant declaration order**, then by payload: in
`enum Option<T> { Some(T) None }`, every `Some` sorts before `None`. Structs order field
by field, in declaration order. Maps and sets have no `Ord`: their equality ignores
insertion order, so presenting that observable iteration order as value order would be a
lie. Deques compare lexicographically from front to back, like lists.

`Data` is the memory boundary, not an operator. It excludes every identity-bearing value
and anything containing one. `Task<T>` and `Channel<T>` require `T: Data`, and the result
of `spawn` must be `Data`; ordinary lists of task or channel handles remain legal. `Data`
implies `Copy`, because identity-free data is duplicable. `Copy` does not imply `Data`:
functions and task/channel handles copy but may not cross an identity-owned payload.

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

fn tally<K: Hash + Copy>(keys: List<K>) -> Map<K, Int> {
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
- A bound is read as a type, so `I: Iterator<Int>` and `T: shapes.Describe` parse: that
  is the shape an interface bound takes. Until G-046's checker lands, a bound other than
  the six traits is refused with `unknown-trait`.
- `Ord` and `Hash` each **imply** `Eq`, so `T: Ord` never needs `+ Eq`.
- `Data` implies `Copy`; no other bound implies `Data`.
- For every ordered value, `a == b` exactly when its derived order compares equal.
- An unbounded parameter supports only what every type supports
  ([chapter 3](03-types.md)), so it can be moved once, stored, returned, and matched.
  Duplicating it requires `T: Copy`.
- `Map<K, V>` carries built-in `K: Hash + Copy`, so the error lands on the type
  (`Map<Float, Int>`), not on a lookup deep inside a body.
- `Set<T>` likewise carries `T: Hash + Copy`, so `Set<Float>` and `Set<T>` in an unbounded
  generic signature are rejected at the type.

Bounds are checked wherever a generic is used, against the resolved type arguments:

```text
error: `Map<String, Int>` must be ordered here: `largest` needs it, but `Map<String, Int>` does not
```

## `sort` and `sort_by_key`

`sort` is an `inout` prelude function on `List<T: Ord>`, dot-callable like any other
([chapter 5](05-functions.md)):

```wzi
var scores = [42, 7, 99]
scores.sort()              // [7, 42, 99]
```

`sort_by_key` is likewise `inout`, but `T` need not be ordered. Its callback returns the
ordered key:

```wzi
var players = [
    Player(name: "Ada", score: 9),
    Player(name: "Lin", score: 12),
]
players.sort_by_key(fn(player) { (Desc(player.score), player.name) })
```

`Desc(key)` reverses that key's lawful derived order without changing equality. It is a
first-class one-payload constructor, so `map(Desc)` is valid. Nested `Desc` restores the
original order, and wrapping a tuple reverses the tuple's whole lexicographic order.

The key callback runs exactly once per element, front-to-back, and every key is obtained
before the list is rearranged. It is an ordinary effect-polymorphic function parameter and
may suspend. A panic or cancellation during key evaluation leaves the list in its original
order, but does not roll back effects the callback already performed. After all keys
return, sorting is stable: equal keys retain their input order, including signed-zero
Float ties under `Desc`.

## User-defined traits

There are none yet, and when they arrive they will not be `trait`/`impl` blocks; Wizzy
has no methods to attach an impl to. Their shape is decided: a named `interface`
declaration whose requirements are ordinary UFCS functions, conformed to **explicitly**
with `conform Type to Interface`, coherent per package graph, and never satisfied by
whichever functions happen to be in scope
([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md), superseding
[ADR-0024](../decisions/0024-derived-traits.md) decision 4). A requirement may carry an
authority ceiling, and one prelude error-conversion interface will serve `try` across
differing error types. `interface` and `conform` are keywords ([chapter 1](01-lexical.md)),
and both declarations parse, but they are still reserved landing sites under
[ADR-0122](../decisions/0122-the-freeze-covers-what-compiles.md): a program that declares
either is refused with `unchecked-interface`, so nothing compiles with them until the M1
implementing record lands their checker with the eight G-046 crucibles
([program map](../../ROADMAP.md#program-map)).
