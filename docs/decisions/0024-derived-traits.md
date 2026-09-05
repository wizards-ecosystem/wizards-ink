# ADR-0024: Traits Are Derived, Not Declared — Operation Traits and Bounds

- Status: accepted; amended by [ADR-0071](0071-identity-payloads-require-data.md), and
  decision 1's `Float` order superseded by
  [ADR-0069](0069-float-order-agrees-with-equality.md); opaque types amended by
  [ADR-0081](0081-opaque-types-seal-construction.md), and `Copy` added by
  [ADR-0082](0082-linearity-is-structural.md)
- Date: 2026-08-24
- Amended by: [ADR-0069](0069-float-order-agrees-with-equality.md) (`Float` order)
- Superseded in part by: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) (decision 4: a user-declared interface is conformed to
  explicitly, never by whichever functions are in scope; the derived operation traits
  stand)

> The historical IEEE/NaN rationale below predates finite `Float`. ADR-0058 excludes
> NaN and Infinity, and ADR-0069 supersedes the `totalOrder` rule with numeric order.
> ADR-0071 later adds `Data`, and ADR-0082 adds `Copy`, derived structural traits with no implication to or
> from the four operation traits decided here.

## Problem

The roadmap put "traits" in v0.2 with four auto-derived instances, and several v0.1
decisions wrote cheques against them: [ADR-0012](0012-generics-in-v01.md) deferred
generic bounds to "traits in v0.2"; [ADR-0021](0021-calls-and-constants.md) said
comparison operators are "supplied by the compiler's auto-derived `Eq`/`Ord`";
[spec/03](../spec/03-types.md) said map keys widen "from v0.2 to any type with
structurally-derived `Eq` + `Hash`"; [spec/08](../spec/08-strings.md) said interpolation
"retargets onto the `Show` trait".

None of that says what a *user-written* trait looks like, and the shape is not obvious:
Wizzy has no methods and no `impl` blocks ([ADR-0020](0020-simplicity-triple.md) — `a.f(b)`
is just `f(a, b)`), so the usual trait/impl machinery has nothing to attach to.

## Decision

**1. The four operation traits are compiler-derived and structural.** `Show`, `Eq`, `Ord` and
`Hash` are not declared anywhere and cannot be implemented by hand. A type has one
exactly when every type it is built from has it:

- `Int`, `String`, `Bool` — all four.
- `Float` — `Show`, `Eq`, `Ord`, but **never `Hash`**: its `==` is IEEE, so `NaN` equals
  nothing, and a hash must agree with equality. `Ord` on `Float` is IEEE **totalOrder**,
  so sorting is total and deterministic ([ADR-0013](0013-numeric-semantics.md)).
- Function types — none of the four.
- `Map<K, V>` — never `Ord`; otherwise as good as `K` and `V`. Its equality already
  ignores insertion order, so its hash does too.
- Tuples, lists, structs and enums — exactly as good as their components. Enums order by
  variant declaration order, then payload.

This keeps [ADR-0021](0021-calls-and-constants.md) intact: `p1 == p2` and `points.sort()`
work on user types, and no user-written function ever hides behind an operator.

**2. Bounds are the only trait syntax.** `<T: Ord>`, `<K: Hash, V>`, `<T: Show + Eq>` on
functions, structs and enums. `Ord` and `Hash` each imply `Eq`, so `T: Ord` never needs
`+ Eq` beside it. An unbounded parameter still supports only what every type supports —
[ADR-0012](0012-generics-in-v01.md)'s rule, now with a way to ask for more.

**3. Bounds are checked where a generic is used**, against the fully resolved type
arguments: at a call, at a constructor, and at any written type. `Map<K, V>` carries a
built-in `K: Hash`, so `Map<Float, Int>` is rejected at the type, not at the lookup.

**4. User-defined traits are deferred, and will not be `trait`/`impl`.** When they land,
the shape they must take in a language with UFCS and no impl blocks is a **named set of
function signatures satisfied structurally** — a type satisfies `Drawable` when in-scope
functions with the right first parameter exist, exactly as `x.draw()` already resolves.
There are no impls, so there is no coherence question to answer; "Rust-style coherence"
in the roadmap was a note about a problem this design does not have. Nothing is built
until an example corpus shows generic code that the four derived traits cannot express.

## Rationale

Deriving structurally rather than declaring is what makes the four traits *free*: there
is nothing to write, nothing to forget, and no way for two backends to disagree, which
matters because [spec/03](../spec/03-types.md) guarantees map iteration order and float
behaviour are identical everywhere. It also keeps the language's promise that operators
never run user code — a derived `Ord` cannot be overridden into something that is not an
order.

Excluding `Float` from `Hash` while keeping it in `Ord` looks asymmetric and is exactly
right: hashing needs an equivalence relation and IEEE equality is not one, while sorting
needs a total order and IEEE totalOrder is one. Saying so in the trait system means the
compiler explains it at the map, instead of the programmer discovering it at 3am.

Deferring user traits is the ADR-0016 evidence rule applied honestly: the corpus does not
yet contain a program that needs them, and inventing `trait`/`impl` syntax for a language
without methods would have added a second dispatch mechanism beside UFCS — the exact
duplication [ADR-0020](0020-simplicity-triple.md) exists to prevent.

## Consequences

- `sort` joins the `List` surface (inout, dot-callable: `xs.sort()`).
- Map keys widen from `Int`/`String`/`Bool` to any `Hash` type: tuples, lists, structs,
  enums, and maps of them.
- Interpolation is now `Show`-checked rather than checked by an ad-hoc "displayable"
  rule, so a generic must write `<T: Show>` to interpolate its parameter.
- `==` on an unbounded type parameter is an error naming the missing bound, where before
  it was an error naming "unbounded type parameters".
- Error-type conversion in `try` ([spec/07](../spec/07-errors.md)) stays undone: it needs
  a `From`-shaped *user* trait, so it waits for decision 4 above.
