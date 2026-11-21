# ADR-0179: A Function's Type Parameter Is Copyable Unless Marked `resource`

- Status: accepted
- Date: 2026-11-02
- Supersedes in part: [ADR-0082](0082-linearity-is-structural.md) (its generic clauses: an
  unbounded parameter as maybe-linear, and `T: Copy` as the way to duplicate one)
- Amends: [ADR-0087](0087-public-opaque-types-carry-the-copy-contract.md) (an opaque
  generic is copyable exactly when its arguments are) and
  [ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) (`<T: Copy + Transfer>` is now
  written `<T: Transfer>`)

## Problem

Under ADR-0082 an unbounded `<T>` meant "possibly a resource". A body could move such a value
once, and duplicating it needed `T: Copy`. Most generic code duplicates: 12 of the 15 generic
functions in the prelude wrote `Copy`, because Wizzy has no stored borrow and `for` over a
`read` parameter is refused, so reading a value twice means copying it.

The default also cost every program that never used a resource. A body compiled for a
maybe-linear `T` must scan a `List<T>` argument for live resources when it is abandoned, and
a slice of such a list cannot share storage. To keep `List<String>` arguments O(1), the
compiler planned a second body for every generic function as if each parameter were `Copy`,
and chose between the two plans per call (`copy_variants`, 938 lines and 496 lines of tests,
with about 150 lines of consumers in the VM, the tree walker, the native tier, the verifier,
coverage and `wzi explain-memory`). Requirement calls, a resource's `close`, and declined
plans still ran the general plan, so the cost model needed a list of exceptions.

No program in the acceptance corpus needed the maybe-linear default. `examples/` has 5
generic functions, all bounded and none taking a resource; the 131 LeetCode solutions, the 11
self-hosted sources and the 7 benchmarks have none.

## Program

[examples/v0.2/traits.wzi](../../examples/v0.2/traits.wzi): `largest<T: Ord>` and
`tally<K: Hash>` duplicate their values and no longer spell `Copy`.
[The resource fixtures](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/resource_generics_move_once_and_plain_generics_copy-03.wzi)
pass a resource to `<resource T>`.

## Decision

**A function's or a conformance's `<T>` means a copyable type. `<resource T>` opts in to
resources, and its body is checked exactly as an unbounded `T` was under ADR-0082.** A
`<resource T>` still accepts `Int`; its body treats every value as if it might be linear.

```wzi
fn twice<T>(x: T) -> (T, T) {
    (x, x)
}

fn pass<resource T>(x: T) -> T {
    x
}
```

Struct, enum and interface parameters stay unrestricted, so `Option<File>`, `List<File>`,
`Iterator<File>` and a user's `Pair<File, Int>` need nothing from their author: ADR-0082's
structural rule already derives their linearity. `resource` on such a parameter is
`resource-type-parameter`, with a fix that removes it. An interface's `Self` is unrestricted
too, since resources conform to interfaces. Built-in generic functions keep the trait masks
their signatures carry; the inventory spells a parameter without `Copy` as `resource`.

`Copy` leaves the surface as a bound. `T: Copy` is `copy-bound`, and `wzi fix` removes it.
`Show`, `Eq`, `Ord` and `Hash` hold only for copyable types (spec chapter 10's table), so
each now implies `Copy`, and `<resource T: Show>` is `resource-with-copy-bound`. `Transfer`
implies nothing, so a function that crosses tasks and keeps its value writes `<T: Transfer>`.

A type argument that may hold a resource, passed where a function takes copyable values, is
`copyable-type-argument`, at the call:

```text
error[copyable-type-argument]: `wrap` takes copyable values, and `Handle` is a resource
help: if `wrap` uses each value exactly once, its author can write `<resource T>`
```

A generic resource's `close` runs for every instance cleanup abandons, so a `close` whose
parameter is copyable only, whose argument is not the resource over exactly its own parameters,
each used once, or whose parameter asks a bound the resource's does not imply, is
`close-signature`. Slicing a list whose elements may be linear is `linear-slice`, which makes
the law unconditional: where a slice is allowed, it is O(1).

The prelude decides each generic by what it does. List `map` is `map<T, resource U>`: a
copyable input and a possibly linear output, so `paths.map(open)` works, and mapping over a
list of resources is a `for` loop. Optional `map` is `map<resource T, resource U>`, since it
holds one value and uses it once. Every other prelude generic is a plain `<T>`.

The per-`Copy`-pattern plan goes. A plain `<T>` body never holds a linear value, so it shares
lists and slices with no second plan, and its function is a value like any other: it has no
cleanup to forward.

## Rejected

- **Compiling each generic body once per `Copy` pattern of its arguments.** This was approved
  earlier the same day, before this record, and is withdrawn by it. It keeps the maybe-linear
  default and pays for it with a second plan per function, a per-call choice between plans,
  and a cost model with exceptions for the calls that cannot choose.
- **Inferring the marker from the body.** Whether a parameter may be a resource would change
  when the body changes, so editing a body could break callers in other modules. ADR-0082
  refused invisible signature constraints for the same reason.
- **A per-value "may hold a resource" fact.** It leaves the surface unchanged and moves the
  question to every use site, where a reader of the signature cannot see it.

## Interactions

- Memory: a `<T>` body shares `List<T>` arguments and slices in O(1) on the VM and the native
  tier with no plan; `wzi explain-memory` no longer reports calls that run a general plan.
  Only a `<resource T>` body that takes a container by value may walk it at exit, and its
  signature says so; a `read` parameter avoids the walk.
- Effects: a plain `<T>` function forwards no cleanup, so it is a function value.
  `<resource T>` functions forward cleanup as before, so `effect-polymorphic-value` still
  refuses them as values, along with callback-forwarding functions such as `filter`.
- Authority: none.
- Concurrency: `Task<T>` is `Copy`, so crossing still asks `Transfer`, never `Copy`.
- Tooling: `wzi fix` removes `T: Copy` and `resource` on a type parameter. Adding `resource`
  for the caller is not offered: an edit applies to the module that holds the diagnostic,
  and the call is often in another module than the declaration; knowing that the body checks
  under `<resource T>` would also need a second check of the declaration. The help says what
  the author writes. `wzi explain` covers each new code.
- Native: a `<T>` body has no linear registers, so it qualifies with no variant; `map` at
  `Int` enters native code as often as before.
- Component boundaries: the marker is part of a generic signature. Widening `<T>` to
  `<resource T>` is compatible for callers; narrowing breaks them. This holds for G-073 and
  G-076 when they publish generic interfaces.
- Self-hosting: none; the self-hosted sources have no generic functions.
- [ADR-0012](0012-generics-in-v01.md) stays compatible: monomorphization is unchanged, and a
  compiled instance may still beat its signature's cost.

## Migration status

M1, before the Foundation Baseline under [ADR-0126](0126-stability-is-earned-in-stages.md).
Nothing has been released, so under [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)
there is no migration epoch. Every program in the tree moved in this change: `Copy` bounds
were removed, and the compiler fixtures that pass resources through generic functions write
`<resource T>`.

## Acceptance

`generic_parameters_say_whether_they_take_a_resource` in [`crates/wizc/tests/traits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/traits.rs) pins the
call diagnostic and its help, the `copy-bound` fix, the refusals on a type parameter, with a
`Show` bound and on a slice, and a plain generic function used as a value beside an
`Iterator<Handle>` conformance. `copyable_generic_bodies_share_their_lists_on_both_tiers` in
the native tests holds `cow_clones` at 0 for a `<T>` body that slices and for `cs.map(f)` over
`List<String>`, on the VM and the native tier, and `map` at `Int` in native code. The corpus
verdicts are unchanged.

## Rationale

Most generic code duplicates, so the default should be the common case and the rare case
should say so in its signature. The two strongest arguments against:

1. **It creates two worlds.** A default library cannot take a resource until its author
   widens it, so generic helpers such as `retry<T>` exclude resource users until then. Swift
   made the same split in [SE-0427](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0427-noncopyable-generics.md):
   generic parameters conform to `Copyable` by default, `~Copyable` suppresses it, and a
   generic API takes a noncopyable type only once its author writes that. Rust's `?Leak` was judged
   "a permanent scar" across the ecosystem in
   [Changing the rules of Rust](https://without.boats/blog/changing-the-rules-of-rust/).
   Those costs came from retrofitting a released language: existing APIs, ABIs and trait
   objects. Wizzy has released nothing, interfaces stay unrestricted so `Iterator<File>` is
   legal now, and widening a function is additive for its callers.
2. **Different rules per declaration kind.** A function's parameter is copyable by default
   while a type's is not. SE-0427 removed inferred conditional copyability as "more confusing
   than helpful". The split here is not inferred: a type has no body to restrict, and
   structural derivation already decides every trait for a type. Linear Haskell makes the
   same split ([Bernardy et al. 2017](https://arxiv.org/abs/1710.09756)): the
   [GHC guide](https://downloads.haskell.org/ghc/latest/docs/users_guide/exts/linear_types.html)
   says "all fields in algebraic data types are linear" by default, while the ordinary arrow
   is unrestricted.

[Austral](https://austral-lang.org/spec/spec.html) gives the opt-in its meaning: a type
parameter in the `Type` universe accepts both kinds of type, and its values "are treated as
though they were `Linear`", which is what `<resource T>` means for its body.

## Revisit if

Resource programs at M2 or v0.3 (file handles, transactions) route resources through
third-party generics often, say one generic call in five; `map` cannot stay in native code
without a second mechanism; or Wizzy adopts stored borrows or read iteration that removes
most of the reasons generic code copies.
