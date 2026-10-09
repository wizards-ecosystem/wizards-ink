# Go capability-gap research handoff, 2026-10-07

This is a temporary, nonnormative handoff for an independent research pass comparing
Go's language and distribution with Wizzy's current specification, decisions, status, and
roadmap. The pass should find capabilities without a clear Wizzy disposition; it must not
assume Go parity is the goal or turn a finding into accepted scope.

## Question

Can every material capability Go provides be classified in current Wizzy records as one of
the following?

- implemented in Wizzy, with evidence and the exact boundary;
- accepted for a named roadmap row or milestone;
- served by a deliberately different Wizzy mechanism, owned by an ADR;
- deferred or refused by an existing decision;
- outside the comparison, with a stated reason; or
- not yet investigated or not clearly owned.

The output is a gap inventory, not a feature wishlist. A Go feature that Wizzy does not
need can be out of scope, but that conclusion needs evidence and a clear boundary. A broad
entry such as `standard library` is not enough to establish that every important library
area has an owner.

## Scope and comparison rules

Compare the current Go release's user-visible language and official distribution, not all
third-party Go packages. The Go distribution includes the language implementation,
compiler, assembler, other tools, runtime, and standard library ([Go toolchains](https://go.dev/doc/toolchain)).
Verify the exact release. Use the [Go specification](https://go.dev/ref/spec), official
toolchain documentation, and the [standard-library index](https://pkg.go.dev/std) as primary
sources.

Review at least these areas:

1. **Language and semantics:** declarations, types and generics, interfaces, methods,
   errors and panic handling, reflection, unsafe operations, directives, and build
   constraints.
2. **Execution and runtime:** compiler pipeline and optimization, garbage collection,
   goroutines, channels and `select`, scheduling, synchronization, atomics, runtime
   introspection, and supported targets.
3. **Build and developer tools:** modules and workspaces, dependency and toolchain
   selection, build and test commands, formatting, vetting, documentation, coverage,
   profiling, tracing, assembly, and C interop.
4. **Standard library:** classify package families and their central jobs, including I/O,
   operating-system access, networking, serialization, crypto, time, text, testing,
   synchronization, and runtime support. Do not attempt a method-by-method port inventory.
5. **Distribution and portability:** supported host/target combinations, cross-compilation,
   installation, toolchain bootstrap, and integration with native code.

Keep three scopes distinct: language semantics, the official toolchain and standard
library, and the wider Go ecosystem. A Go ecosystem service is not automatically a
language feature. Likewise, do not compare Wizzy's compiler crate alone with Go's whole
distribution and present the difference as a language-feature count.

## Wizzy records to reconcile

Start from current owners; use the historical Godfile only to trace a decision, never as a
second backlog.

- [Current status](../../STATUS.md) for what is implemented and where it stops.
- [Program map and roadmap subtraction](../../ROADMAP.md), especially M1 through M7,
  deferred/refused scope, and the decision points.
- [Language specification index](../spec/README.md), the [standard-surface inventory](../spec/prelude-inventory.md),
  and each applicable spec chapter.
- [Decision index](../decisions/README.md), especially ADR-0005 (suspension), ADR-0028
  (standard-library scope), ADR-0127 (self-hosting), ADR-0128 (foreign boundaries),
  ADR-0129 (build authority), and ADR-0130 through ADR-0135 (failure, identity,
  concurrency, interfaces, and systems types).
- [Vision and identity register](../vision.md), [tooling design](../design/tooling.md),
  and the relevant compiler, memory, concurrency, and authority designs.
- [Godfile reconciliation](godfile-reconciliation-2026-09-04.md) and its archived source,
  as historical evidence only.

Known starting dispositions, to verify against the current tree:

- Broad standard-library growth is explicitly deferred unless a real crucible requires
  it ([ADR-0028](../decisions/0028-stdlib-scope.md); [roadmap subtraction](../../ROADMAP.md#roadmap-subtraction)).
- Packages, sandboxed build plugins, the native C ABI, and Wasm components have roadmap
  owners; those entries do not imply they are implemented.
- Wizzy has chosen structured task/value concurrency and explicit resource rules instead
  of copying Go's concurrency and memory model. Distinguish the accepted design from its
  current implementation and later multicore/actor work.
- Unrestricted native pointer programming and hidden lifecycle scripts are refused. Do
  not treat this as a refusal of all C interop or all build extensions.

## Questions the pass must settle

1. Which Go capabilities already have complete, current Wizzy dispositions, and which
   records own them?
2. Which capabilities have only a broad umbrella entry whose acceptance does not name the
   relevant user-visible behavior?
3. Which apparent gaps are intentional differences, and which have no decision or roadmap
   owner? Check especially reflection, build constraints/directives, runtime and profiling
   tools, target/architecture support, and standard-library families.
4. For every candidate gap, what concrete Wizzy program or user need would demonstrate
   that the capability belongs in scope? What simpler existing mechanism may already
   satisfy it?
5. Does closing the gap require a specification, design decision, roadmap row, clearer
   acceptance in an existing row, or only an explicit out-of-scope disposition?

## Required handoff result

Return a concise matrix with one row per material capability or tightly related package
family:

| Go capability | Go source | Wizzy disposition | Canonical owner | State/evidence | Gap or next question |
| --- | --- | --- | --- | --- | --- |

Use links to official Go sources and current Wizzy files. Mark claims as implemented,
specified, planned, deferred, refused, or unclassified; do not infer `implemented` from a
design sketch or a roadmap heading. For an unclassified item, state why it may matter,
the smallest discriminating example, and the evidence needed to decide it.

End with: (a) confirmed uncovered areas, (b) false-positive gaps already handled by an
existing alternative, (c) deliberate non-goals needing no change, and (d) any exact
clarification or decision proposal for the owner. Do not edit normative records or add
roadmap work during discovery. Any adopted change follows the repository's decision and
roadmap process.
