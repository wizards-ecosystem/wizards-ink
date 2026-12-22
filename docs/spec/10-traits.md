# Wizzy Spec, 10. Traits (v0.2)

This chapter defines the six derived traits, bounds, `sort`, explicit interfaces and
conformances, and the derived JSON encoding.

Decisions: [ADR-0024](../decisions/0024-derived-traits.md),
[ADR-0058](../decisions/0058-float-is-total.md),
[ADR-0067](../decisions/0067-set-and-deque.md),
[ADR-0069](../decisions/0069-float-order-agrees-with-equality.md),
[ADR-0071](../decisions/0071-identity-payloads-require-data.md),
[ADR-0077](../decisions/0077-ordering-keys-are-evaluated-before-mutation.md),
[ADR-0082](../decisions/0082-linearity-is-structural.md),
[ADR-0179](../decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md),
[ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md),
[ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md),
[ADR-0027](../decisions/0027-serialization.md), and
[ADR-0159](../decisions/0159-json-preserves-optional-states.md).

Wizzy has six traits. Nobody implements them, and there is no
`trait` or `impl` keyword: they are **derived structurally** by the compiler, and their
only surface syntax is a **bound** on a type parameter. `Copy` has none: a function's
`<T>` is copyable unless it is marked `resource` ([below](#copyable-and-resource-parameters)).

| Trait | What it buys | Written as |
| --- | --- | --- |
| `Show` | a text form, so `{x}` can interpolate it | `<T: Show>` |
| `Eq` | structural `==` and `!=` | `<T: Eq>` |
| `Ord` | `< <= > >=`, `sort`, and ordering keys | `<T: Ord>` |
| `Hash` | being a map key or set element | `<K: Hash>` |
| `Transfer` | crossing to another task: copied when identity-free, otherwise moved | `<T: Transfer>` |
| `Copy` | duplicating a value rather than moving it | never: a function's plain `<T>` has it |

The compiler derives one more property the same way. `Data` means identity-free: the value
holds no task or channel handle, function, resource, or root capability. It decides whether
a crossing copies or moves, and it appears in the table below for that reason, but it is
not a trait a program can write: `<T: Data>` is `unknown-trait`
([ADR-0175](../decisions/0175-five-cuts-give-each-job-one-spelling.md)). It becomes a bound when
`Shared` or a graph domain needs one, so the name is reserved: `interface Data` is
`reserved-interface-name`.

## Derivation is structural

A type has a trait exactly when everything it is built from has it.

| Type | `Show` | `Eq` | `Ord` | `Hash` | `Data` | `Transfer` | `Copy` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Int`, `String`, `Bool` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Bytes` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Int8` to `Int128`, `Uint8` to `Uint128` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Range` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Fault` | **✗** | **✗** | **✗** | **✗** | ✓ | ✓ | ✓ |
| `Secret` | ✓ (`<redacted>`) | **✗** | **✗** | **✗** | **✗** | ✓ | ✓ |
| `Float` | ✓ | ✓ | ✓ | **✗** | ✓ | ✓ | ✓ |
| `Float32`, `Float64` | ✓ | **✗** | **✗** | **✗** | ✓ | ✓ | ✓ |
| `fn(...) -> T` | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| `Task<T>` | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| `Channel<T>` | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ |
| resource | ✗ | ✗ | ✗ | ✗ | ✗ | as its fields | ✗ |
| opaque type from another module | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ | as its arguments, unless a resource |
| `Map<K, V>` | as `K`, `V` | as `K`, `V` | **✗** | as `K`, `V` | as `K`, `V` | as `K`, `V` | as `K`, `V` |
| `Set<T>` | as `T` | as `T` | **✗** | as `T` | as `T` | as `T` | as `T` |
| `Heap<T>` | as `T` | as `T` | **✗** | **✗** | as `T` | as `T` | as `T` |
| tuple, `List<T>`, `Deque<T>`, ordinary struct, enum | as its parts | as its parts | as its parts | as its parts | as its parts | as its parts | as its parts |
| `Desc<T>` | as `T` | as `T` | reverse of `T` | as `T` | as `T` | as `T` | as `T` |

`Float` is ordered but never hashable. Every Float is finite, so its numeric order is
total. The two signed zeros are equal and compare equal, while `Show` preserves their
sign; stable sorting therefore retains their input order. The no-`Hash` boundary from
ADR-0024 remains deliberately conservative: numerical equality is not an application's
key identity, so code must choose and normalize an `Int` or `String` key explicitly. A
`Float` anywhere inside a type rules that type out as a map key.

Every integer type orders by value and hashes by value, so a `Uint8` key and a `Uint128`
element work as an `Int` does. A raw float, `Float32` or `Float64`, has no `Eq`, no `Ord`,
and no `Hash`: IEEE 754 comparison makes a NaN unequal to itself and unordered against
everything, so a derived `==` would not be an equivalence and a derived order would not be
total ([ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)).
A raw float anywhere inside a type therefore rules out `==`, ordering, and keys for that
type, while `Show`, `Data`, `Transfer`, and `Copy` still hold. Code that needs identity compares
`num.to_bits(x)`, and code that needs an order sorts by `num.total_key(x)`
([chapter 3](03-types.md#raw-floats)).

Enums order by **variant declaration order**, then by payload: in
`enum Option<T> { Some(T) None }`, every `Some` sorts before `None`. Structs order field
by field, in declaration order. Maps and sets have no `Ord`: their equality ignores
insertion order, so presenting that observable iteration order as value order would be a
lie. Deques compare lexicographically from front to back, like lists.

`Data` is the memory boundary, not an operator. It excludes every identity-bearing value
and anything containing one. A `Data` type is also `Copy`, because identity-free data is
duplicable. A `Copy` type need not be `Data`: functions and channel handles copy but
may not cross an identity-owned payload. A type is `Data` exactly when it is both `Copy` and
`Transfer`, with one exception: a `Secret`, and anything holding one, is `Copy` and `Transfer`
but not `Data` ([ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md)). So generic code that crosses tasks and keeps its value writes
`<T: Transfer>`, since a function's parameter is copyable already.

`Transfer` says what may cross to another task. Every `Data` type has it, and crosses by
copy. A resource, and any aggregate of resources, has it exactly when every part it can
contain is `Data` or itself `Transfer`; such a value crosses by move, so the sender's
binding is gone afterwards. A function, a task or channel handle, the root `Caps`, an
opaque type from another module, and anything containing one stay on their task, so a
`Transfer` value holds no task handle.
`Task<T>` and `Channel<T>` require `T: Transfer`, and so does the result of `spawn`
([chapter 11](11-concurrency.md#crossing-between-tasks)); ordinary lists of task or channel
handles remain legal.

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
- A bound names one of `Show`, `Eq`, `Ord`, `Hash` and `Transfer`, or an interface
  ([below](#interfaces)), written as a type: `<T: Describe>`, `<I: Iterator<Int>>`,
  `<T: shapes.Describe>`. A bound that names neither is `unknown-trait`, and one that names
  a type is `not-an-interface`. `Copy` is never written: `T: Copy` is `copy-bound`, and
  `wzi fix` removes it.
- `Ord` and `Hash` each **imply** `Eq`, so `T: Ord` never needs `+ Eq`. `Show`, `Eq`,
  `Ord` and `Hash` each imply `Copy`, because the table above gives none of them to a type
  that is not `Copy`.
- For every ordered value, `a == b` exactly when its derived order compares equal.
- `Map<K, V>` carries built-in `K: Hash`, so the error lands on the type
  (`Map<Float, Int>`), not on a lookup deep inside a body.
- `Set<T>` likewise carries `T: Hash`, so `Set<Float>` is rejected at the type.

Bounds are checked wherever a generic is used, against the resolved type arguments:

```text
error[missing-bound]: `Map<String, Int>` must be ordered here: `largest` needs it, but `Map<String, Int>` does not
```

### Copyable and `resource` parameters

A function's or a conformance's type parameter is **copyable**: `<T>` admits only `Copy`
types, so its body may duplicate a value freely. `<resource T>` admits every type, a
resource included, and its body treats each value as possibly linear: it can be moved
once, stored, returned, and matched, and not duplicated
([chapter 12](12-resources.md)). That holds at every type argument: passing a `resource T`
value on moves it even where the argument is a copyable type such as `Channel<Int>`.

```wzi
fn twice<T>(x: T) -> (T, T) {
    (x, x)
}

fn pass<resource T>(x: T) -> T {
    x
}
```

A struct's, an enum's, or an interface's parameter takes any type, with no marker: its
structure decides whether the whole is linear, so `Option<File>`, `List<File>`,
`Iterator<File>` and `Pair<File, Int>` need nothing from their declarations. `resource` on
such a parameter is `resource-type-parameter`. An interface's `Self` likewise takes any
type, so a resource can conform.

- A type argument that may hold a resource or a task handle, passed where a function takes
  copyable values, is `copyable-type-argument`. Its help names the parameter the function's author can mark,
  as in `<resource V>`, when the body uses each value once. For a function that comes with the
  language, it points at a `for` loop, `pop` or `remove` instead. When an interface bound on the
  same argument also fails, only that bound is reported.
- A `resource` parameter cannot also carry `Show`, `Eq`, `Ord` or `Hash`
  (`resource-with-copy-bound`): those imply `Copy`, and no resource has them.
- A resource's `close` takes the resource applied to distinct type parameters of its own, and
  each asks no more than the resource's parameter at that position: `<resource T>` where the
  resource's parameter takes any type, and no bound the resource does not imply.
  `resource Box<T>` is closed by `fn close<resource T>(b: Box<T>)`, and `resource Box<T: Eq>`
  by `fn close<T: Eq>(b: Box<T>)`. Cleanup runs that `close` for every instance, whatever its
  arguments hold, so `fn close<T>(b: Box<T>)`, `fn close(b: Box<Int>)`,
  `fn close<T>(b: Box<Option<T>>)`, a repeated parameter as in `Pair<T, T>`, and a bound the
  resource lacks, such as `T: Hash` for `Box<T: Eq>`, are each `close-signature`, and so is a
  type parameter the argument does not use. Writing `Box<T>` in the signature already requires
  `Box`'s own bounds of `T`, so in practice a `close` restates its resource's bounds exactly.
- A list whose elements may be linear, such as a `List<T>` under `<resource T>`, cannot be
  sliced (`linear-slice`), so a slice is O(1) wherever it is allowed
  ([chapter 3](03-types.md)).
- A plain `<T>` function forwards no cleanup, so it is an ordinary function value. A
  `<resource T>` function that may abandon a value forwards that value's cleanup the way a
  higher-order call forwards its callback, so it is refused as a value
  (`effect-polymorphic-value`).

```text
error[copyable-type-argument]: `wrap` takes copyable values, and `Handle` is a resource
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

## Interfaces

An **interface** is a named set of function signatures, its **requirements**. A type meets
an interface only where a `conform` declaration says so, and the declaration supplies one
ordinary function per requirement
([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md), superseding
[ADR-0024](../decisions/0024-derived-traits.md) decision 4). Whether a type conforms never
depends on which functions a module happens to import, and there is no `trait` or `impl`.

```wzi
interface Describe {
    fn describe(value: Self) -> String
}

struct Point {
    x: Int
    y: Int
}

conform Point to Describe {
    fn describe(point: Point) -> String {
        "({point.x}, {point.y})"
    }
}

fn main() uses io {
    print(Point(x: 1, y: 2).describe())
}
```

### Declaring an interface

- An interface holds requirements and nothing else: function signatures with no body.
  A requirement with a body is `requirement-body`, and any other member is
  `expected-requirement`.
- `Self` names the conforming type, and only inside an interface. Every requirement takes
  the conforming type first, as `Self` or `inout Self`; that parameter is what a call
  dispatches on (`requirement-receiver`). `Self` may appear elsewhere in the signature too.
- An interface may take type parameters, `interface Iterator<Item>`, which each
  conformance and bound supplies. Its parameters take derived bounds only. A requirement
  takes no type parameters of its own (`generic-requirement`) and no defaults
  (`requirement-default`).
- A requirement's `uses` clause is its **authority ceiling**: every implementation must fit
  under it, and a requirement with no clause admits no authority. Widening a public
  interface's ceiling is an interface break
  ([ADR-0080](../decisions/0080-uses-projects-nominal-captures.md)).
- A function-typed requirement parameter is lent for the call: a caller may pass a closure
  that captures its `var`s, so no implementation stores it, returns it, or captures it in
  a closure of its own ([chapter 5](05-functions.md)). A parameter of any other type is
  not lent, even one a bound makes a function type: a closure passed for it is held to
  the escaping rules, and an implementation may keep it under
  [chapter 5's effect rules](05-functions.md#the-rank-1-boundary).
- `pub interface` exports the interface, and its requirements may not name a private type
  (`private-in-public`). An interface's name is never one of the six traits' or `Data`,
  declared or imported (`reserved-interface-name`), so `T: Ord` always means the trait.
- An interface is not a type: `fn show(x: Describe)` is `interface-as-type`. A function
  takes any conforming type through a bounded type parameter, `fn show<T: Describe>(x: T)`.

### Conforming a type

```wzi no-parse
conform Pair<T: Describe> to Describe { ... }
```

- The header names the conforming type and then exactly its own type parameters, in
  order, each with the bounds the conformance needs: `conform Point to Describe`,
  `conform List<T: Show> to Describe`. The conformance covers the type for every argument;
  a parameter named like a type, as in `conform List<Int> to Describe`, is
  `conformance-target`, and so is a parameter count that is not the type's, as in
  `conform Int<T> to Describe`. The type may be a struct, an enum, or a built-in or
  prelude type.
- A conformance's derived bounds, as in `conform List<T: Show> to Describe`, are judged
  where the conformance is declared, so whether a type meets them is one answer in every
  module. An opaque type has its derived traits only in its own module
  ([chapter 9](09-modules.md#opaque-public-types)), so when that module is not the
  conformance's, `List<Token>` for an opaque `Token` conforms in no module, `Token`'s own
  included.
- The block holds one function for each requirement, with the requirement's name, and
  nothing else (`expected-implementation`, `missing-requirement`,
  `duplicate-implementation`, `unknown-requirement`). Each is an ordinary function of the
  module, callable by name and by dot wherever its visibility allows, including before the
  block, and overloaded by its first parameter like any other function. The conformance's
  type parameters are its leading type parameters, with their bounds; it declares none of
  its own.
- An implementation has its requirement's signature with `Self` read as the conforming
  type and the interface's parameters as the conformance's arguments: the same parameter
  types, `inout` marks, parameter names after the receiver, and result, and no defaults
  (`requirement-mismatch`, which names the requirement).
- An implementation's inferred authority must fit under its requirement's ceiling. The
  check runs where the conformance is declared, not where it is called
  (`ceiling-exceeded`), because a call through the interface is checked against the
  ceiling alone.
- A conformance has no visibility of its own (`pub-conformance`): it holds wherever its
  type and its interface can be named.

### Where a conformance may be declared

A conformance is declared with the type, with the interface, or with a nominal type
written directly as one of the interface's arguments: in the package that owns one of
them ([ADR-0158](../decisions/0158-a-local-interface-argument-owns-its-conformance.md)).
The modules of one package share that ownership, so a package may
conform any of its own types to any interface, any type to an interface it declares, and
any type to an interface instance that names one of its types as an argument, such as a
standard error's `conform ParseError to ConvertsTo<AppError>` where the package declares
`AppError`. An import alias names a type without owning it, and a type parameter or a
standard container around a package's type, as in `ConvertsTo<List<AppError>>`, owns
nothing. A conformance between standard types and a standard interface is
`foreign-conformance`; the program wraps the type in a struct it declares and conforms
that. The added owner grants permission to declare and never chooses between
conformances: overlap is refused as below.

### One conformance per type and interface

A type conforms to an interface in at most one place in a program. A second conformance
is `duplicate-conformance`, naming the module of the first, wherever the two are declared.
Interface arguments tell interfaces apart: `conform ParseFailure to ConvertsTo<AppError>`
and `conform ParseFailure to ConvertsTo<CliError>` are two pairs. Their implementations are
two functions named `convert` whose first parameter is a `ParseFailure`, overloads of one
name, so the two conformances are declared in different modules. Two conformances whose
arguments could be equal, such as `conform Box<T> to ConvertsTo<T>` beside
`conform Box<T> to ConvertsTo<Int>`, are one pair.

### Calling through a bound

A bound names an interface beside the derived traits: `<T: Describe>`,
`<T: Show + Describe>`, `<I: Iterator<Int>>`. It is checked where the generic is used, like
a derived bound; a type argument that does not conform is `missing-bound`. Only a
function's or a conformance's type parameters take an interface bound
(`interface-bound-place`), because only a call goes through one.

On a receiver whose type is a bounded parameter, the bound's requirements are the
nearest candidates for a call by dot or by name, so `value.describe()` and
`describe(value)` call the requirement; two bounds of one parameter that both require the
name are `ambiguous-call`. A call by name reaches a requirement only with an argument it
could dispatch on, its first, unlabelled or labelled as the receiver, so inside a bounded
function `describe()` calls an ordinary `describe` as it does anywhere. On a concrete
receiver the call is ordinary UFCS and resolves to the function the conformance declared.
There is no second dispatch path: a requirement call runs the implementation that the type
argument's conformance supplies.

A call through a bound carries its requirement's ceiling as authority, supplied by the
caller's type argument, and every behavior facet, because the implementation it reaches is
chosen by that argument.

The prelude's `Iterator<Item>` is such an interface:

```wzi
struct Countdown {
    from: Int
}

conform Countdown to Iterator<Int> {
    fn next(counter: inout Countdown) -> Int? {
        if counter.from == 0 {
            return None
        }
        counter.from -= 1
        Some(counter.from + 1)
    }
}

fn total<I: Iterator<Int>>(items: inout I) -> Int {
    var sum = 0
    while let Some(n) = items.next() {
        sum += n
    }
    sum
}

fn main() uses io {
    var counter = Countdown(from: 4)
    print("{total(&counter)} {counter.from}") // 10 0
}
```

A call through a bound is an ordinary call of the implementation the type argument's
conformance supplies: an `inout` receiver is written back, and a panic or the call-depth
limit stops it as it stops any call. The conformance is chosen where a call to the bounded
function is written, from the type arguments there, so:

- A bound's type argument must be settled where the call is written. One that nothing
  settles is `cannot-infer`; written type arguments settle it, as in
  `first_of<List<Point>, Point>(points)`.
- A function with an interface bound is called and never passed as a value
  (`bounded-fn-value`), because a function type has no place for the conformances a call
  passes. A closure that makes the call is a value: `values.map(fn(v) { describe(v) })`.
- A resource's `close` takes no interface bound (`bounded-close`), because cleanup runs it
  where no call chooses a conformance ([chapter 12](12-resources.md)).

### What interfaces do not have

No default implementations, no interfaces extending interfaces, no interface values or
existential types, no requirement-level type parameters, and no associated types or
constants. Each is outside ADR-0133 and waits for a program that needs it.

The prelude declares two interfaces. `ConvertsTo<Target>` has one requirement,
`fn convert(error: Self) -> Target`, with no `uses` clause, so a conversion exercises no
authority. An error type conforms to it for each error type it converts into, and `try`
converts a propagated error through that one conformance, on the `Err` path only
([chapter 7](07-errors.md#try)). A conversion is also an ordinary function, callable by
name, by dot, and through a bound.

`Iterator<Item>` has one requirement, `fn next(items: inout Self) -> Item?`, also with no
`uses` clause: `next` advances the value it is given and answers `None` once it is
exhausted. A type becomes an iterator by conforming to it, and generic code consumes one
through a bound, `<I: Iterator<T>>`, with `while let Some(item) = items.next()`. `for` does
not consume an iterator: its iterable set stays `List`, `Map`, `Set`, `Deque`, `Bytes`,
`Range`, `Stride`, and `Arena` ([chapter 4](04-expressions-and-control-flow.md)), and no prelude
collection conforms to `Iterator`. A program that declares its own `Iterator` uses its own,
because a module's declaration shadows the prelude's.

### Derived JSON

`std.json` reads and writes JSON documents for every type that has an encoding
([ADR-0027](../decisions/0027-serialization.md),
[ADR-0159](../decisions/0159-json-preserves-optional-states.md)). The encoding is derived
from the type's declaration, and each type has exactly one:

```wzi
import std.json

struct User {
    id: Int
    name: String as "user_name"
    email: String?
}

fn load(text: String) -> Result<User, json.Error> {
    json.parse(text)
}

fn save(user: User) -> String {
    json.write(user)
}
```

`json.parse<T>(text) -> Result<T, json.Error>` reads a document as `T`, and
`json.write<T>(value) -> String` writes one. Both are bounded by `std.json`'s public
interface `Json`, which generic code writes as `<T: json.Json>`. A standard type below
has `Json` when its parts do, and a struct or enum has it when every part of it does and
it is declared in a module that imports `std.json`, by module or by a type inside it. A
module that never imports `std.json` derives no codecs and pays nothing for them, and
asking for an encoding of one of its types is `missing-bound` saying so. The encodings:

| Type | Encoding |
| --- | --- |
| `Bool`, `String` | `true`/`false`, a string with JSON escapes |
| `Int`, `Int8` to `Int128`, `Uint8` to `Uint128` | an integer number token with the exact value |
| `Float` | a number token: the shortest text that reads back as the same `Float` |
| `Bytes` | an array of its byte values, each an integer from 0 to 255 |
| `List<T>` | an array |
| `Map<String, V>`, with a copyable `V` | an object, in the map's order |
| struct | an object of its fields under their external names, in declaration order, leaving out a field that is `None` |
| enum | a one-key object `{"Variant": payload}` |
| `Option<T>` | `null` for `None`; see below for `Some` |
| `json.Value` | the document it holds |

An enum's payload is `null` for a variant without one, the value for one positional
payload, an array for several, and an object of external names for a labeled variant:
`Shape.Rect(1, 2)` is `{"Rect":[1,2]}` and `Role.Member(team: "core")` is
`{"Member":{"team":"core"}}`. A struct field or a label that is `None` is left out, as the
Language Server Protocol, the Model Context Protocol and JSON-RPC leave out an absent member,
and every other `None`, in a list, a map, a positional payload or a whole document, is `null`.
`Some(value)` is the encoding of `value` when `T`'s encoding never produces `null`, and
`{"Some": value}` when it can, so every
optional layer keeps its states: as `Option<Option<Int>>`, `None` is `null`,
`Some(None)` is `{"Some":null}`, and `Some(Some(1))` is `{"Some":1}`. Which form a layer
takes depends on its type, never on the value or a setting.

Reading follows the same shapes. An integer is read from its token exactly, never through
`Float`: a fraction or exponent is accepted only when the number it writes is whole, and
a value outside the type's range is an error. `Bytes` reads only an array of integers
from 0 to 255, and any other element is an error at its index. Unknown object keys are ignored. A
missing key and `null` both read as `None` for an optional field, and a missing key is an error for
any other. A duplicate key in one object is a syntax error. An error carries a path into the document or a line
and column in the text, and `json.message(error)` joins them:
`users[1].user_name: expected String, found Int`, `tiny: 256 does not fit in Uint8`,
`line 1, column 6: the document ends inside an array`.

A function, a task or channel handle, a resource, an opaque type, a tuple, a raw
`Float32` or `Float64`, and a map whose keys are not `String` have no encoding, and
asking for one is `missing-bound` naming the part, as in "`App.run` is a function,
which has no JSON encoding". A raw float is converted to a finite `Float` first, with `Float(x)` or
`x.checked_float()` ([chapter 3](03-types.md#raw-floats)). The encoding is not
configurable: `as "key"` on a field is the only thing a declaration changes about it
([chapter 3](03-types.md#structs)), and a hand-written conformance to `Json` is
`derived-conformance`. A program that needs another shape converts its value into a type
whose encoding is that shape, such as `json.Value`, with an ordinary function.

The codec a type carries is a conformance to `Json` that the compiler generates as
ordinary Wizzy source from the declaration and checks like any other. Its requirements
are private to `std.json`: no other module calls them, so the only way in is
`json.parse` and `json.write`.
