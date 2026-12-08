# ADR-0234: Mechanised proof waits for Core and covers only the laws the language claims in public

- Status: accepted
- Date: 2026-12-07
- Extends: [ADR-0042](0042-theory-sequencing.md) (no theorem gates a release; `mechanized` is the top evidence class),
  [ADR-0224](0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md) (the executable Core machine is the instrument that finds bugs)
- Amends: [ADR-0042](0042-theory-sequencing.md) decision 3 (a `mechanized` claim is checked by the Lean development's own
  command, not by the build)

## Problem

`mechanized` is the class that gates the strongest wording of a public claim (G-121), and nothing is `mechanized`.
ADR-0042 defines the class as Lean "breaking the build when the core drifts" and ADR-0023 once promised it by v0.2, but
no record says when the work starts, what it covers, what proof environment it uses, or whether a proof may block a
landing. Core is still moving: records keep changing its rules. A development started now is rewritten with
every change; one never started leaves the claims at `argued` for good.

## Decision

**There is no proof assistant for M0 to M4 and never for the compiler itself. The executable Core semantics with
differential testing finds bugs and keeps doing so. When Core stops moving at M4, a Lean 4 development of a Core
subset lives in `formal/`: linear ownership with moves and cleanup, and effects and capabilities. It is built by its
own command, never by `cargo`, and never gates a landing. It covers the laws Wizzy makes public claims about:
authority and capability soundness, value semantics and exclusivity, transfer and cleanup. G-121's `mechanized`
strength gates the strongest wording, and no weaker class may borrow the word.**

1. **Scope.** The subset is the part of [formal/core.md](../formal/core.md) those laws need, with its rules named as
   Core names them (`[R-CLEAN]`, `[R-UNWIND]`, `[R-CALL]`). The target is syntactic type soundness, progress and
   preservation, for a small calculus. A semantic model in separation logic is out of scope.
2. **Not the compiler.** A verified compiler (CakeML, CompCert) is deliberately not attempted. The compiler is judged by
   the oracle, the corpus and the differential and fuzz targets.
3. **No gate.** The development has its own build command and result. A failing proof blocks the claim that needs it,
   never a landing, a release or CI. Until a law is proved, public wording stays at `argued`.
4. **The multicore runtime** is checked by `loom` model checking on the code that ships, not by a separate model of its
   protocols.

## Rationale

**Why Lean 4.** One language holds the definitions, the proofs and an executable model, so the Core rules can run as
well as be reasoned about; its tooling is actively developed, Mathlib supplies the library work a development needs,
and language mechanisations are now written in it. **The cost:** Rocq has the more mature programming-language
metatheory libraries, and Iris, the separation-logic framework behind RustBelt, exists only there. Lean's weaker
ecosystem is the reason for item 1's scope: syntactic soundness of a small calculus needs no such library.

**Prior art.** RustBelt (Jung et al., POPL 2018) is the semantic soundness proof for Rust's ownership in Coq on Iris;
Wizzy takes its choice of laws, not its model. Oxide (Weiss et al.) gives a syntactic account of Rust's ownership and
borrowing on a small calculus, the shape item 1 follows. The WebAssembly mechanisations, Watt's in Isabelle (CPP 2018)
and WasmCert in Coq, show the style Wizzy takes: an executable specification first, proofs about it second; here that
specification is Core and its oracle. CakeML and CompCert are what item 2 declines. `loom` checks a concurrent program's
interleavings under the C11 memory model by running its code.

**Why not now.** The oracle already catches an engine that disagrees with a Core rule. Proofs over a moving Core cost a rewrite per change and find nothing the oracle did not. At M4 the cost of
change is paid once.

## Consequences

- Nothing changes in the build, the tests or CI today. No `formal/` directory or Lean file exists until M4 ends.
- G-121's row cites this record. Public wording about these laws stays `argued` until a theorem is `mechanized`.
- When the development lands, ADR-0042's class table and [design/formal.md](../design/formal.md)'s note on a Lean CI job
  are read with this record: a Lean result is not part of a landing check.

## Revisit if

- Review finds a soundness bug in Core that differential testing could not have found.
- A public claim needs `mechanized` before M4.
