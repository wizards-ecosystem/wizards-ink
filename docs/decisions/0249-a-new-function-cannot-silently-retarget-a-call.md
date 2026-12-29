# ADR-0249: A new function cannot silently retarget a call

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md) and
  [ADR-0120](0120-shadowing-yields-a-call-it-cannot-take.md) (local shadowing)
- Extends: [ADR-0049](0049-callable-fields.md) and
  [ADR-0070](0070-dot-call-viability-is-input-local.md) (ambiguity on competing meanings)

## Problem

A call of `xs.get(0)` can reach the prelude. Adding a local `get(xs: List<Int>, at: Int)`
that also accepts it currently makes the same spelling call the new function. A direct
`get(xs, 0)` can change in the same way. Neither call names the change. The previous
shadowing rule intended to keep function calls simple, but it permits an edit to
silently change behavior.

## Program

[The fitting-function program](../../crates/wizc/tests/programs/core/a_dot_call_takes_the_function_that_fits.wzi)
is accepted: a local `get` with a `Uint8` index yields to the prelude's `get` when
the index cannot fit `Uint8`. [The refusal program](../../crates/wizc/tests/programs/refusals/a_dot_call_names_one_function.wzi)
adds a local `get` with an `Int` index. Both `xs.get(0)` and `get(xs, 0)` then require
an explicit choice.

## Decision

For an unqualified direct or dot call, candidates are considered within the existing
local, home-module and prelude boundary. The checker tests input viability in every
receiver-matching tier. One viable candidate is the call. A viable candidate in a
nearer tier and one in a farther tier make `ambiguous-call`, regardless of result type
or source order. A new definition may therefore require an explicit choice, but cannot
silently retarget an existing call.

A candidate whose receiver matches but whose written arguments do not still yields to
the existing per-call fallback. A candidate rejected only for a missing bound keeps
the existing `missing-bound` diagnostic. Qualified direct calls name their module
without considering another tier. Imports remain outside the dot-call candidate set.
The callable-field ambiguity rule is unchanged.

## Rejected

- Keep local shadowing and document the hazard. A routine new definition could still
  change an existing call's behavior without a diagnostic.
- Prefer the older home-module or prelude candidate. That would silently ignore the
  local function the author wrote for the receiver and make direct and dot calls differ.

## Interactions

Memory, effects, authority, concurrency, native calling and component boundaries do
not change. Tooling diagnoses the overlap as `ambiguous-call` in both compilers and
continues to resolve qualified calls directly. Self-hosting uses the same rule in the
compiler written in Wizzy.

## Migration status

The change lands before the Foundation Baseline under
[ADR-0126](0126-stability-is-earned-in-stages.md). A pinned project that relied on
local shadowing gets an ambiguity diagnostic when it adopts this compiler. It can
qualify the intended function or rename its local function.

## Acceptance

The existing refusal corpus checks both direct and dot spelling against a local
`get` and the prelude's `get`, while the existing fitting-function corpus checks
fallback when the local function cannot accept the call.

## Rationale

Input-local viability already decides callable-field collisions. Applying the same
criterion across the bounded UFCS tiers keeps the answer independent of result context
and declaration order. Fallback still handles wrappers whose signatures differ.

## Revisit if

The overlap diagnostic rejects common wrappers that cannot reasonably name their
intended target, with a retained program that demonstrates the problem.
