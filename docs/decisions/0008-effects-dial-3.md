# ADR-0008: Effects Always Visible, Machine-Maintained ("Dial 3")

- Status: accepted (amended by ADR-0018); the surface row is the authority projection
  of the full capture summary under
  [ADR-0080](0080-uses-projects-nominal-captures.md)
- Date: 2026-08-23

## Problem
The draft wanted effects "ideally inferred" *and* usable as security boundaries — which
conflict: fully-inferred effects mean a dependency can silently gain network access with
no human-visible signal. It also hard-coded an effect list including `ai`, contradicting
its own "AI is a library, not a language dependency" section.

## Decision

> **Correction — [ADR-0080](0080-uses-projects-nominal-captures.md):** "effects" below
> means the nominal authority projection. A bare signature proves authority freedom, not
> referential purity, and the full capture summary may also contain behavior facets and
> unknown/top.

Every effectful function's signature carries a compiler-verified `uses` clause showing
its true, complete effects; a bare signature is a proof of purity. Humans never maintain
the clauses — `wzi fix`/IDE insert and update them; stale or dishonest clauses are
compile errors with one-keystroke fixes. Effects are namespaced (`fs.read` ⊂ `fs`) and
**extensible by libraries** (`effect ai` is declared by an AI library; the compiler has
no built-in list). Higher-order functions are implicitly effect-polymorphic. Panics are
not effects. Parsed-but-unchecked in v0.1; enforced v0.2.

## Rationale
Total signature honesty at every level, with the bookkeeping paid by the machine — the
language's core thesis operating as designed. Chosen by the language owner over
"inferred-private/declared-public" for the stronger-typed feel. Alternatives' failure
modes: invisible effects defeat auditing; hand-maintained clauses are Java checked
exceptions.

## Revisit if
Real-corpus signal that clause churn in diffs is noisy enough to hurt review — the
mitigation is diff-tooling that folds machine-maintained lines, not weakening the dial.
Measured once against the inferred-private alternative on 2026-09-04
([study](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/uses-boundary-study-2026-09-04.md)): the signal was absent, and the
alternative left four of seven measured in-module effect changes with no source trace,
and a fifth visible only on the `close` hook rather than on the caller that inherited it.
