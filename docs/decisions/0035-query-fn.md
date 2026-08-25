# ADR-0035: `query fn` — Memoization the Compiler Guarantees

- Status: accepted
- Date: 2026-08-24
- Extends: [ADR-0008](0008-effects-dial-3.md), [ADR-0029](0029-marked-core.md)
- Closes: [considerations.md §10](../considerations.md)

## Problem

Purity is committed as a *checking device*: a bare signature is a compiler-verified proof
that a function cannot touch the world. Nothing decided whether it is also a *user
feature*.

The feature it enables is memoization that is actually correct. Every language offers
caching — `lru_cache`, `React.memo`, memoize decorators — and none of them check the
precondition, so a cached function that reads a clock or a global silently returns stale
answers. Wizzy is in a position to make the cache legal only where it is right.

The evidence is unusually clear for both halves. Facebook's Skip built exactly this,
proved the semantics sound, and died of adoption economics its successor company named
outright — "teams have already picked their languages" — economics that do not apply to
a language designed around the feature from day one. And the costs are honestly
quantified: fine-grained incremental interpretation pays ~20× memory for ~13× speed
(Chordata, 2026), so the win exists only at coarse grain, opt-in.

## Decision

**`query fn` is a language feature. Its semantics are decided now; it is implemented
after v0.1.**

**1. The primitive.**

```wzi
query fn layout(doc: Document) -> Layout {
    ...
}
```

- Legal **only** on a signature with no `uses` clause — provably pure and deterministic.
  A `query fn` with an effect clause is an error at the declaration, not a runtime
  surprise.
- No `inout` parameters in v1. A query is a function from values to values.
- **Keys are structural value equality**, so every parameter type must have `Eq` and
  `Hash` ([ADR-0024](0024-derived-traits.md)). That is the rule which constrains
  collection API design, and it is why this is decided before the standard library
  hardens ([ADR-0028](0028-stdlib-scope.md)).

**2. Mutable inputs are explicit.** `Source<T>` is a revision cell: a query may read one,
and writing it invalidates whatever depended on it. Ambient mutable state is not
reachable from a query by construction, because a query has no effects.

**3. Eviction is specified semantics, not an implementation detail.** *A result may be
evicted and recomputed at any time, and no program can tell.* That is a statement about
observability, and it is only true because the function is pure — which is checked. It
is also what makes §4's `incremental ≡ batch` theorem
([ADR-0029](0029-marked-core.md)) pay rent in user-visible semantics rather than sitting
in a paper.

**4. Caches are per-green-thread in v1.** Confinement means no synchronisation and no
atomics. Shared caches wait for `Shared<T>` and inherit its acyclicity rule
([ADR-0032](0032-shared-acyclic.md)).

**5. Incremental collections are the growth path.** DBSP-style `IncrSet`/`IncrMap` land
as an ordinary ring library ([ADR-0028](0028-stdlib-scope.md)) after v0.1. The theory is
**already mechanized in Lean** (VLDB 2023 best paper; existing Lean development to
port), and its purity precondition — which Feldera cannot check for its Rust user
functions — is a type-level fact here.

**6. The cost is documented, not hidden.** Opt-in per function, coarse granularity by
default, never ambient. Memory ceilings and interned hashing for large keys. `wzi
explain-memory` reports what a query holds.

## Why decide now and build later

The keyword and the legality rule are what constrain other design — chiefly what a
collection may be, since every query parameter needs structural equality and hashing.
Deciding after the standard library hardens is deciding late. The cache itself competes
with the memory engine and the capability runtime for v0.2/v0.3, and loses on the
evidence rule ([ADR-0016](0016-corpus-split-and-gates.md)): no program that should work
currently does not.

## Consequences

- `query` becomes a reserved word now, so the grammar stays open.
- Determinism is a precondition, which ties this to
  [ADR-0030](0030-deterministic-simulation.md): hash-container iteration must stay
  deterministic for query results to be legal, and it already is.
- The compiler already operates this machinery internally (the Salsa spine), so the
  implementation has a working reference in the same repository.
- A `query fn` may call a component ([ADR-0026](0026-interop-components.md)) exactly
  when that component was instantiated with no capabilities — its imports are its
  effects, so an import-free component is pure by the same rule as everything else. That
  falls out; no extra rule.

## Revisit if

Real programs want a query over `inout` data, or a shared cache before `Shared<T>`
exists. Both are pressure on v1's deliberate restrictions rather than on the feature, and
both are answered by a superseding ADR with the program that motivated it.
