# ADR-0078: Contracts Use Clauses, Not Closed Syntax

- Status: accepted
- Date: 2026-08-27
- Supersedes: [ADR-0036](0036-verification-dial.md) decision 1's refinement
  `where` syntax and [ADR-0018](0018-research-pass-refinements.md)'s `@nosuspend`
  spelling
- Amends: [ADR-0056](0056-reserved-ledger.md)
- Reaffirmed by: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (no source `nosuspend`, D08)

## Problem

Two accepted designs spend syntax that a later accepted design permanently shuts.
ADR-0036 writes refinements inside types with `where`, while ADR-0056 keeps `where` only
as a teaching error. ADR-0018 writes `@nosuspend`, while ADR-0047 rejects annotations and
ADR-0056 shuts `@`. The ledger attributed the first conflict to trait bounds and left the
second implicit; neither attribution superseded the records that still claimed the syntax.

The conflict is observable already. The lexer must either reserve the spellings it
diagnoses or admit syntax the formatter, parser, function types, and query API do not
represent. Memory cannot choose which accepted record governs a source file.

## Decision

**`where` and `@` stay shut, and neither has a replacement annotation.**

Refinement obligations use the function-contract clauses ADR-0036 already reserves:
`requires` for inputs and `ensures` for results. A contract is part of the function that
owns the obligation, rather than a second type grammar inside one parameter:

```wzi no-parse
fn get(xs: List<Int>, i: Int) -> Int
    requires i >= 0 && i < xs.len()
{
    xs[i]
}
```

There are no refinement types in v0.x. A named invariant is an ordinary type with a
checked constructor; an unnamed call-site obligation is a `requires` clause. The
verification dial, deterministic e-graph default, gradual runtime checks, and optional
SMT notch remain as ADR-0036 decides.

Suspension is an inferred semantic fact. Contexts that require non-suspension ask the
compiler's derived predicate and receive a diagnostic at the operation that may suspend.
The fact is available through compiler queries and function-value capture information; it
is never asserted with an annotation and never projected into `uses` merely to recover a
spelling. No `nosuspend` word is reserved.

The permanently shut ledger is a current language commitment, not a claim that evidence
can never supersede an ADR. A future accepted feature that genuinely requires a shut word
or character must move it explicitly and carry the migration; an unresolved proposal does
not reserve syntax.

## Rationale

`requires` already means “a caller must establish this” and avoids two mechanisms for the
same obligation. It also keeps contracts on signatures, where tools can render and diff
them without teaching every type position a predicate grammar. Wrapper types remain the
answer when an invariant must travel as data.

Replacing `@nosuspend` with a word annotation was refused for the same reason ADR-0047
refuses attributes: the property is compiler-derived, and the useful error is the
suspending operation in a context that forbids it. A promise that can be checked belongs
on a semantic construct only when callers depend on the promise; no such source-level
consumer has been demonstrated for non-suspension.

This decision is reconciliation evidence, not a syntax preference: the later closed
ledger, shipped lexer diagnostics, formatter, and query model all implement one side of
both contradictions, while neither losing spelling has an implementation or acceptance
program.

## Revisit if

A program needs a refinement value to cross an API without a nominal wrapper, or a public
non-suspension promise is needed for compatibility rather than local checking. The
superseding record must include that program and explain why `requires`/`ensures` or an
inferred predicate cannot express it.
