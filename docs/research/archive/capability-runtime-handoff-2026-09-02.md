# What the v0.3 capability runtime may assume, 2026-09-02

> **Archived 2026-09-06.** A historical handoff, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

> **Completed 2026-09-03, first step only.** "The first thing v0.3 should build" below is
> built: `fn main(caps: Caps)` receives a compiler-owned opaque root, materialized from the
> launch that authorized it
> ([ADR-0123](../../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md),
> [spec/09](../../spec/09-modules.md), `crates/wizc/tests/capabilities.rs`). Everything under
> "What v0.3 must not assume" still holds except the first bullet: there *is* an unforgeable
> capability value now, and nothing attenuates it. This note records what changed; the
> assessment below is left as it was written.

The v0.3 tranche adds a root capability handed to `main` and an attenuation API
([ROADMAP](../../../ROADMAP.md) under "v0.3: Authority + reach",
[design/authority.md](../../design/authority.md)). This record says what that work can rely
on from the layers below it, and what it must not mistake for already built.

Nonnormative. Accepted decisions and the normative spec remain law.

## What holds, and what pins it

**Layer 1, capture summaries, is complete and nominal.** Effects are inferred rank-1
across the call graph, fixpointed through recursion and implicitly polymorphic in
`fn`-typed parameters. Private `uses` clauses are checked in both directions and public
ones are canonical ceilings. Effect kinds are module-owned declarations (`effect ai`), so
the compiler hard-codes no list. `crates/wizc/tests/effects.rs` holds 45 cases and
`authority.rs` holds the derived-report law.

Two of those cases are new and worth naming here, because they cover the surfaces that
moved most recently. [ADR-0092](../../decisions/0092-dot-calls-reach-the-type-s-home-module.md)
sends a dot-call to the receiver type's home module and
[ADR-0093](../../decisions/0093-an-import-may-name-a-type.md) brings an imported type's
variants into scope bare. Both change *where a name resolves*, which is exactly the shape
of a laundering bug: a summary that did not follow the moved path would let authority
arrive at a caller with no clause naming it. It does follow. A `uses fs.read` function
reached only through a home-module dot-call, on a value built from a bare imported
variant, is reported at the calling function and at its caller, and the fix names the
whole clause.

**Layer 3, launch narrowing, is built and is exactly what its flags say.** `wzi run
--allow io --allow fs.read` and `--deny-all` shrink what a program may do before `main`
runs. The check is exhaustive because effects are checked, and a grant is a namespace, so
`--allow fs` covers both halves of it. Requested authority only ever shrinks.

**A scoped grant is refused rather than widened.** Narrowing to one target is a capability
value, and capability values do not exist, so the compiler says so instead of approximating
it. That refusal is the load-bearing part of the current design's honesty and must survive
v0.3: an attenuation API that silently accepts what it cannot enforce is worse than one
that does not exist.

## What v0.3 must not assume

- **There is no capability value.** Nothing is unforgeable at run time today; authority is
  a compile-time projection plus a pre-`main` gate.
- **There is no runtime attenuation after `main` starts.** Layer 3 is a preflight, not a
  sandbox. It is not an OS boundary and cannot become one by adding flags.
- **Stored function types carry no effect row.** A structural callable placed in a field, a
  list, or a return type deliberately loses authority precision, and
  `an_effectful_function_value_may_not_escape` is the rule that keeps that loss sound.
  Effect rows in stored function types are v0.3 work and they change this boundary.
- **There is no package boundary.** `wzi capabilities` reports both halves, but install-time
  approval diffs, a resolver, and an approval store are unbuilt, so
  [ADR-0039](../../decisions/0039-ambient-boundary.md)'s `ambient-across-boundary` error has no
  boundary to fire at yet.
- **A bare signature proves authority freedom, not referential purity.** It says nothing
  about termination, determinism, allocation, or suspension
  ([spec/13](../../spec/13-effects.md)). The test suite used to call this purity in four
  places; it no longer does, because a name that states the wrong law is where the wrong
  law comes back.

## The first thing v0.3 should build

The root capability handed to `main`, and nothing else, until it is real. Everything above
it in the design (attenuation, scoped grants, manifests carrying declared beside inferred)
is expressible once an unforgeable value exists, and none of it is expressible before.
[ADR-0081](../../decisions/0081-opaque-types-seal-construction.md)'s opaque construction seal
is the mechanism that makes such a value unforgeable, and it already ships, so this is
assembly rather than design.

The order that keeps each step honest: root capability into `main`; attenuation by ordinary
methods on it; the scoped grant that Layer 3 currently refuses; then the package boundary
that gives `ambient-across-boundary` something to guard. Each step should turn one current
refusal into a check, and no step should widen what the compiler claims before the runtime
can enforce it.
