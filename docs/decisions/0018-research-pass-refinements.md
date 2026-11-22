# ADR-0018: Research-Pass Refinements (Batch)

- Status: accepted (amends ADR-0003, 0004, 0005, 0008, 0009, 0010, 0012, 0014);
  `Float` clauses superseded by ADR-0058 and ADR-0069
- Amended by: [ADR-0209](0209-observable-cleanup-is-lexical.md) (the budgeted deferred-free queue never holds a value that reaches a channel)
- Extended by: [ADR-0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)
  (immortal counts: the process root owns every immortal node for the life of the process)
- Date: 2026-08-23
- Amended by: [ADR-0032](0032-shared-acyclic.md) (Shared/cycle policy),
  [ADR-0057](0057-strings-count-characters.md) (String slices only), and
  [ADR-0069](0069-float-order-agrees-with-equality.md) (`Float` equality/order law);
  `@nosuspend` superseded by
  [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md), and effect-exempt tracing
  superseded by [ADR-0080](0080-uses-projects-nominal-captures.md); the merge-driver
  algorithm is refined by [ADR-0103](0103-uses-merge-is-base-aware.md); mutating iteration
  is completed by
  [ADR-0106](0106-mutating-iteration-is-an-exclusive-element-projection.md) and then removed
  by [ADR-0181](0181-for-inout-leaves-the-language.md); a bare
  function type on an `inout` parameter has a fixed row under
  [ADR-0169](0169-an-inout-function-parameter-has-a-fixed-row.md)

> The historical `Float` and canonical-NaN text below is superseded. `Float` is finite
> under [ADR-0058](0058-float-is-total.md), and its equality and order follow
> [ADR-0069](0069-float-order-agrees-with-equality.md).

## Problem
A six-report adversarial research pass ([docs/research/](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/README.md)) was run
over every decided pillar before implementation. It confirmed all core directions and
surfaced specification gaps, superseded algorithms, and hidden contradictions. This ADR
records the resulting amendments in one place; the normative text lives in the updated
specs and design docs.

## Decisions

**Effects (amends ADR-0008)** — Function *types* carry an optional effect component:
bare `fn(A) -> B` in a **parameter position** is implicitly effect-polymorphic; bare in a
**field or return type** means pure; `fn(A) -> B uses net` when storing/returning
effectful functions. Trait method declarations may carry `uses` bounds. The `suspend`
effect is tracked internally but **never displayed** in `uses` clauses (derivable;
displaying it would recreate function coloring as churn). The historical `@nosuspend`
restriction is superseded by ADR-0078; non-suspension is inferred and checked where a
context requires it. Effect mocking uses **tail-resumptive capability values**
(`with fs = FakeFs(...) { ... }`), never delimited-continuation handlers (multi-shot
continuations are incompatible with Perceus non-atomic RC). Autofix hygiene: canonical
clause ordering, parent-effect rollup, a semantic merge driver for `uses` lines shipped
with the toolchain, CI distinguishing effect-added (human ack) from effect-removed
(auto-clean). A blessed `debug.trace` intrinsic is effect-exempt (flagged in release).

**Authority (amends ADR-0009)** — Convenience free functions are sugar over an implicit
capability parameter carried by a distinguished **`ambient` effect**; cap-strict mode =
deny `ambient` at a boundary (one stdlib, visible hybrid boundary). `--allow`/`--deny`
flags are normatively pre-`main` attenuation of the root capability. Manifest derivation:
union of **ground effects** (effect variables excluded) of public API + init; entries
`category [+ best-effort scopes]` from literal-argument constant propagation;
`unsafe.ffi`/`proc.spawn`/dynamic-load render as ⊤ full-authority, never peers of
`fs.read`. Approval is **diff-based only**, acknowledgments in the lockfile. Capabilities
are copyable by default; `resource`-typed only when authority is fused with protocol
state.

**Memory (amends ADR-0010)** — Confinement is **per green thread**, not per OS thread;
the scheduler's park/steal/resume release/acquire handoff is a documented, TSan-tested
memory-model contract. Biased RC is **rejected** (OS-thread-keyed, breaks under
migration). The allocator is part of the model: mimalloc-style cross-thread delayed
free. Reuse analysis is **drop-guided, frame-limited** (OOPSLA'22), superseding original
Perceus reuse. Channel sends: unique root → **move** (zero copy/atomics), else deep-copy;
eager `mark_mt` promotion only at `Shared<T>`/actor construction. **Immortal counts**
for interned strings/metadata/constants. `inout` compiles as ownership threading with
**uniquify-chain** opcodes for nested paths. Drop is **iterative**
(freed-objects-as-worklist) with a budgeted deferred-free queue for large drops. Debug
cycle detector: O(1) header registration on `Shared<T>` + trial deletion + leak-at-exit
backtraces. Wasm: RC-in-linear-memory always (WasmGC is the wrong model); VM-on-Wasm
green threads need nothing from Wasm; AOT-Wasm gated on stack-switching.

> **Correction, 2026-09-07:** the frame-limited reuse paper is ICFP 2022, not OOPSLA
> 2022 ([frontier integration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/frontier-review-integration-2026-09-07.md#source-verification));
> the amendment is unchanged.

**Value semantics (amends ADR-0003)** — **Inout paths**: `&xs[i]`, `&p.pos.x`, `&m[k]`
are valid inout arguments; exclusivity extends to path disjointness; overlapping
same-base indexed paths rejected (`xs.swap(i, j)` in stdlib). **Slices**: `xs[a..b]`,
`s[a..b]` are COW values sharing the buffer. ADR-0057 later removes the String bracket
form in favor of unit-explicit named slicing; the List rule remains. `for inout x in &xs`
is v0.2 ownership-threaded element projection, completed by ADR-0106.
**Closures**: escaping closures capture by value and mutating a captured variable in
one is a **compile error**; non-escaping closure parameters (not stored/returned —
inferred) may capture `inout`; the reducer pattern is the documented architecture for
long-lived state. Exclusivity checking is fully static (no dynamic checks needed —
protected by these rules).

**Traits & generics (amends ADR-0012, forward-decides v0.2)** — The VM executes
**type-erased** with uniform values (dictionary passing when bounds land);
monomorphization applies only to AOT/native backends. v0.2 traits: Rust-style coherence
(one impl per (trait, type), strict orphan rule, no specialization), generic params only,
and **automatic structural derivation** of Show/Eq/Ord/Hash for types whose components
conform (explicit impl in the owning module replaces). Float: single `Eq`/`Ord`; `==` is
IEEE (`NaN != NaN`); `compare` is IEEE totalOrder; Float has no `Hash` (excluded from
map keys mechanically).

**Errors (amends ADR-0004)** — One `try` covers its **entire operand expression**
(Swift scoping); the operand must begin on the same line as `try`. `try!`/`try?`
deferred (`.unwrap()`/`.unwrap_or()` cover v0.1).

**Grammar (amends ADR-0014)** — Continuation set: drop trailing `.`; add the
leading-token rule (a line starting with `.` continues the previous statement). Prefix
operators (`-`, `!`, `&`) are whitespace-sensitive: flush against their operand.
**Unused non-unit expression results are compile errors** (kills the dead-statement
hazard). `&` is legal only as the first token of a call argument.

**Runtime semantics (new, from ADR-0005's design)** — Preemption is **fuel-based**
(BEAM): ~4000 reduction units, checked at call entries and loop back-edges; every loop
is preemptible. **Cancellation** is level-triggered, delivered at suspension and fuel
points; cleanup runs cancellation-shielded with its own fuel; first child failure
cancels siblings, errors aggregate into `ErrorGroup` ordered by spawn order; channel
handoff is atomic under cancellation. **Map iteration is insertion-ordered, guaranteed**
(update keeps position; remove+reinsert moves to end). **NaN is canonical** language-wide
(Wasm deterministic profile; native canonicalizes at observation points). VM:
register-based, type-specialized opcodes, no NaN-boxing; green threads are plain data on
heap VM stacks.

**Compiler architecture (amends ADR-0001/0011 implementation guidance)** — Stage 0 is
built on a **Salsa query spine from day one** (rowan lossless CST, resilient
recursive-descent + Pratt parser, outline-first item trees, the tree-walker as an
`eval` query); flattened arena AST + slot-resolved environments so v0.1 carries into
the VM. Diagnostics carry fix-its with `MachineApplicable`/`MaybeIncorrect`
applicability; SARIF is an emitter (`--format=sarif`), not the internal model. Typed
holes: checker types every parseable program (error-type unifies); `???` traps with
structured `HoleReached`. AI API priority: diagnostics(partial) → expected_type + hole
fits → MCP server → allowed_effects → possible_tokens last.

> The **Salsa query spine** requirement above is superseded by
> [ADR-0143](0143-the-compiler-owns-its-incremental-state.md): the compiler owns a compact
> incremental spine behind the same `RootDatabase` facade, because Salsa owns input, memo,
> revision and destruction state its public API cannot admit, reserve, remove or drain,
> which G-024 requires, and because ADR-0127 places the query service inside the
> self-hosting closure. Nothing else in this paragraph changes: the lossless CST, the
> resilient parser, the outline-first query graph, the arena AST and the one-library,
> many-thin-frontends architecture all stand.

## Rationale
Every amendment traces to a specific finding with primary sources — see the six reports
in [docs/research/](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/README.md). Directions were confirmed; what changed is
wording that was unsound (OS-thread confinement), algorithms that were superseded
(original Perceus reuse), semantics that were undefined (cancellation, map order, NaN),
and promises that needed honest boundaries (effect syntax at data boundaries; manifest
scopes as best-effort).

## Revisit if
Individually, per the underlying ADRs' revisit clauses; this batch does not change any
revisit bar.
