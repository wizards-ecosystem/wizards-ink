# ADR-0008: Effects Always Visible, Machine-Maintained ("Dial 3")

- Status: accepted (amended by ADR-0018)
- Date: 2026-08-23

## Problem
The draft wanted effects "ideally inferred" *and* usable as security boundaries — which
conflict: fully-inferred effects mean a dependency can silently gain network access with
no human-visible signal. It also hard-coded an effect list including `ai`, contradicting
its own "AI is a library, not a language dependency" section.

## Decision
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
