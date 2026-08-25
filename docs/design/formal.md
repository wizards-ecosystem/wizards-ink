# Design: The Theory Track — Wizzy Core and Its Theorems

Decision: [ADR-0023](../decisions/0023-theory-first.md), sequencing amended by
[ADR-0042](../decisions/0042-theory-sequencing.md).

**The rule, since 2026-08-24.** The written calculus is a release gate and gates v0.3. No
theorem gates a release; mechanization is a track ordered by what each theorem protects.
Every guarantee names its **evidence class** in the sentence that claims it — `specified`,
`argued`, `mechanized`, `assumed` — and a guarantee stated without its class is the same
defect as a `uses` clause that lies.

The previous rule, "each theorem lands *before or with* the feature it guarantees," is
gone. It was unmeetable as written: a theorem is a statement about an artifact, the
data-race-freedom theorem is about Wizzy Core, and Wizzy Core was written down nowhere — so
the gate asked for a proof about something unspecified, and structured concurrency shipped
straight through it.

**Status, 2026-08-24: the calculus is written; no theorem is.**
[formal/core.md](../formal/core.md) covers the shipped surface, which is what the v0.3 gate
asks for. Every theorem below is now *statable*, and its class moves from "not yet
`specified`" to `specified` — a definition, not a result. Nothing in this document is
`argued` or `mechanized`, and green threads are not proven race-free.

## Why a formal core

Wizzy's pitch is that the compiler holds a rich, machine-checkable model of what
programs do. A theory-first language backs that with proofs, not vibes: a small core
calculus that the surface language elaborates into, and mechanized theorems for the
guarantees the docs promise. The 2025-26 bar is set by other people's work — OCaml's
DRF-à-la-Mode (POPL 2025) and Verona's Reggio (PLDI 2025) ship machine-checked data-race
freedom. Wizzy's combination (inout + COW values + green threads) is plausibly race-free,
and here its class is neither `argued` nor `mechanized`: nobody has proven it, ours
included. That proof is the one this track exists to write.

## Wizzy Core (the calculus)

**Written: [formal/core.md](../formal/core.md).** This is the gate, and it gates v0.3
([ADR-0042](../decisions/0042-theory-sequencing.md)).
It needs no proof assistant, and it must cover what has **shipped** rather than what is
planned — values and `let`/`var`, `inout` paths and COW, capture-set effects, pattern
matching, `spawn`/`scope`/channels, and resources. A calculus that does not cover the
shipped surface grounds no claim about it, which is the position the language is in today.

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

## Theorems (in track order)

Ordered by what each one protects, not by which version ships next. **Status** is the
evidence class today, and every row is short of even `specified` until the calculus
lands — a theorem about an unwritten artifact has no class at all.

| Theorem | Statement (informal) | Status | Leans on |
| --- | --- | --- | --- |
| Type soundness | well-typed Core programs don't go wrong (progress + preservation) | `specified` ([T1](../formal/core.md#8-stated-properties)) | standard; marked-calculus error nodes included (Hazel) |
| Effect soundness | a bare-signature function performs no effect; `uses` sets over-approximate actual capability use | `specified` ([T2](../formal/core.md#8-stated-properties)) | Capless (OOPSLA 2025), Effekt capability-passing |
| Exclusivity/aliasing | inout paths never alias observably; value semantics preserved under COW + reuse | `specified` ([T3](../formal/core.md#8-stated-properties), [T4](../formal/core.md#8-stated-properties)) | MVS (Racordon), FBIP/Perceus papers |
| **Data-race freedom** | well-typed programs with spawn/scope/channels/`Shared` have no data races | `specified` ([T5](../formal/core.md#8-stated-properties)) — stated, not proven, and the feature it covers shipped a version ago | DRF-à-la-Mode (POPL 2025) as template |
| Scope/cancellation semantics | scope exit guarantees child quiescence; ErrorGroup determinism; shielded cleanup terminates under fuel | `specified` ([T7](../formal/core.md#8-stated-properties)) | Trio's informal model, formalized |
| Fuel scheduling bounds | latency/starvation bounds for reduction-count preemption | `specified` ([T6](../formal/core.md#8-stated-properties)) — no academic treatment to lean on | BEAM folklore made rigorous |
| Manifest soundness | derived capability categories are a sound over-approximation; scope-soundness once capture tracking lands | not yet `specified` — manifests are outside Core | capslock's caveats as the negative baseline |

Memory-engine correctness (Perceus garbage-freedom, drop-guided reuse, TRMC) is
**imported, not re-proven** — the Koka line's published proofs cover the algorithms we
specified; our obligation is faithful implementation plus the green-thread confinement
contract. Both are `assumed` in the sense of
[ADR-0042](../decisions/0042-theory-sequencing.md): the imported results hold for the
published algorithms, and that ours are those algorithms is an assumption the
implementation carries, not a theorem. Confinement is TSan-tested and is an axiom of the
DRF proof rather than a consequence of it.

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
