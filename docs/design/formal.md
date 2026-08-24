# Design: The Theory Track — Wizzy Core and Its Theorems

Decision: [ADR-0023](../decisions/0023-theory-first.md). Runs parallel to the
implementation roadmap; each theorem lands *before or with* the feature it guarantees.

## Why a formal core

Wizzy's pitch is that the compiler holds a rich, machine-checkable model of what
programs do. A theory-first language backs that with proofs, not vibes: a small core
calculus that the surface language elaborates into, and mechanized theorems for the
guarantees the docs promise. The 2025-26 bar is set: OCaml's DRF-à-la-Mode (POPL 2025)
and Verona's Reggio (PLDI 2025) ship *machine-checked* data-race freedom; Wizzy's
combination (inout + COW values + green threads) is plausibly race-free and **nobody has
proven it** — that proof is ours to write.

## Wizzy Core (the calculus)

A small typed core with:

- values (structs/enums/collections as inductive data), `let`/`var`, blocks
- functions with by-value and `inout` parameters (second-class accesses, MVS-style —
  Racordon's mutable value semantics is the direct foundation)
- **capability values and capture-set effects**: a function's effect *is* the set of
  capabilities its body may use (the Capless/Caprese direction, ADR-0023); the surface
  `uses` clause renders this set
- pattern matching, `Result`/`try` as sugar over match
- `spawn`/`scope` over a fuel-metered small-step semantics; channels as move-or-copy
- the mode vocabulary for the memory analysis (uniqueness, locality) so Perceus/OxCaml
  results transfer

Surface-to-core elaboration is specified per spec chapter as the interpreter is built —
the interpreter and the calculus grow together and cross-check each other.

## Theorems (in landing order)

| Theorem | Statement (informal) | Lands | Leans on |
| --- | --- | --- | --- |
| Type soundness | well-typed Core programs don't go wrong (progress + preservation) | with v0.1-v0.2 | standard; marked-calculus error nodes included (Hazel) |
| Effect soundness | a bare-signature function performs no effect; `uses` sets over-approximate actual capability use | v0.2 (with Dial-3 enforcement) | Capless (OOPSLA 2025), Effekt capability-passing |
| Exclusivity/aliasing | inout paths never alias observably; value semantics preserved under COW + reuse | v0.2 | MVS (Racordon), FBIP/Perceus papers |
| **Data-race freedom** | well-typed programs with spawn/scope/channels/`Shared` have no data races | **before structured concurrency ships** | DRF-à-la-Mode (POPL 2025) as template |
| Scope/cancellation semantics | scope exit guarantees child quiescence; ErrorGroup determinism; shielded cleanup terminates under fuel | v0.2 | Trio's informal model, formalized |
| Fuel scheduling bounds | latency/starvation bounds for reduction-count preemption | publishable contribution, v0.2+ | none exists — BEAM folklore made rigorous |
| Manifest soundness | derived capability categories are a sound over-approximation; scope-soundness once capture tracking lands | v0.3 | capslock's caveats as the negative baseline |

Memory-engine correctness (Perceus garbage-freedom, drop-guided reuse, TRMC) is
**imported, not re-proven** — the Koka line's published proofs cover the algorithms we
specified; our obligation is faithful implementation plus the green-thread confinement
contract (TSan-tested, and stated as an axiom of the DRF proof).

## Mechanization

**Lean 4** — fitting (its runtime is our memory-model precedent, and the 2026
capability-classification work mechanizes in Lean), with mathlib-style CI: proofs live
in the repo, break the build when the core drifts. Iris/Coq remains the fallback if
concurrent separation logic is needed for the DRF theorem (DRF-à-la-Mode is
Iris-verified; porting its skeleton may be cheaper than re-deriving in Lean — decided
when the proof starts).

## Serving the non-AI engineer

Every artifact here is human-first: the calculus is the definitive answer to "what does
this construct *mean*"; theorems replace trust-me claims in docs; and the same compiler
queries that serve agents serve structure editors, refactoring tools, and plain
`wzi check`. Nothing in the language, toolchain, or theory requires an AI anywhere —
that is itself a stated invariant ([vision.md](../vision.md)).
