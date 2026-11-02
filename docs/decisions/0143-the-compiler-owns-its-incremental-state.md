# ADR-0143: The compiler owns its incremental state

- Status: accepted
- Extended by: [ADR-0177](0177-three-kinds-of-compiler-limit.md) (a program-cell hit stays a read, and limits are of three kinds)
- Date: 2026-09-13
- Supersedes: [ADR-0018](0018-research-pass-refinements.md), **Compiler architecture**, only
  the requirement for a Salsa query spine
- Reaffirms: the lossless syntax tree, the resilient parser, the arena AST, the shared
  compiler queries, incremental editor behavior, and every source-language decision in
  ADR-0018

## Problem

[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) requires
hostile input to stay inside declared compiler limits, and requires long-lived compiler
state, cancelled work, discarded candidates, and final database destruction to have bounded
ownership and retirement. The application accounts for the values it constructs. Salsa
0.28.2 also owns state which its public API cannot admit, reserve, remove, or drain.

The concrete failing path is a cold tracked query. Salsa inserts a claim into the private
`SyncTable` hash map before it emits `WillExecute`; that insertion can allocate or grow the
table. Query execution then grows a private dependency set and allocates an inline
dependency record. Publishing allocates a memo with `Box::new`; replacing it retains the old
allocation in `deleted_entries` until a later revision reset. Input creation allocates fixed
pages of 128 entries, and LRU eviction clears eligible values while retaining input, memo,
and dependency shells. These capacities and retained replacements are not exposed for
reservation or removal, and the unstable memory report omits claim-table capacity and
deleted memo entries.

The whole-program tracked function has two non-database arguments, so Salsa also creates an
implicit `check_memo::interned_arguments` ingredient. It owns the program and optional
prelude tuple, sharded key-map capacity, generations, revision state, and memo tables.
Neither the compiler's retained-owner report nor Salsa's unstable memory report exposes that
complete owner.

An application mirror cannot repair this. It would have to reproduce Salsa's private
memo-validation and revision logic to predict whether a call takes the cold path, and an
event hook observes the allocation after it happened. Charging every call as cold would be a
proxy for hidden state rather than accounting for the owner that actually exists.

**Self-hosting decides the rest.**
[ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) places the **query
service** inside the closure, and closes the substrate list to "exactly Rust, assembly,
platform code, the allocator, the scheduler, and code generation". An incremental query
engine is not on that list, so no third-party engine survives M4. The choice was never
whether to own a spine but when: write a small one now, against a specification this
repository authored, and carry that specification across the rewrite; or keep Salsa and, at
M4, reimplement its semantics from its source, in a new language, with no specification,
matched closely enough that A builds B builds C stays byte-identical. The second defers the
work and removes the specification that would make it checkable.

## Program

The accepted behavior is exercised through the public `Session` API:

1. Open `module-01.wzi`, whose source is valid.
2. Edit it to the syntactically broken `module-02.wzi` and compare the lexed, parsed,
   lowered, and diagnostic views with a fresh compilation of that source.
3. Revert to `module-01.wzi` and require the exact original views.
4. Repeat alternating edits, discarded prepared edits, budget refusal, cancellation, and
   file cycling while the live project size stays fixed.

The cold run executes every affected phase once. A no-op edit executes none. A changed module
reruns its own lex, parse, lower, and analyze phases plus the current whole-program check;
unchanged modules reuse their phase results. Reverting to a retained alternate input may
reuse its results. Refused, cancelled, panicking, and discarded work never replaces the
published revision.

## Decision

**The stage-0 compiler owns a compact incremental query spine behind the existing exclusive
`RootDatabase` facade.** It implements the compiler's real input and query shapes directly
instead of delegating their ownership to a generic query engine.

Fixed-width generational handles index application-owned text, source, module, program, and
role arenas. A handle is a slot and generation; only that scalar pair implements `Hash` and
`Eq`. Fingerprints select collision buckets during admission, then metered byte equality
establishes identity. A stale generation is invalid. No map key contains source text, a
module graph, or an attacker-sized ID slice.

Every arena record has an explicit owner count. A live `Session` owns one active and at most
one spare immutable version graph. An edit builds a complete candidate graph, replaces the
unpublished spare root, and publishes by swapping active and spare roots. Dropping a root
recursively releases records whose owner count reaches zero, removes their scalar bucket
entries, and returns their slots to a metered free list. The number of live records is
therefore a function of live and prepared project state, not edit history. A database has no
public raw handle, setter, cache, or query escape.

Each source version has fixed cells for lex, parse, and lower results. Each module version
has one analyze cell. Each program version has one whole-program check cell. The program
cell replaces Salsa's hidden interner for `(Program, Option<ModuleFile>)`. The phase DAG uses
fixed dependency variants: none for lex, one for parse and analyze, and two for lower.
Handles and generations select storage; hashes only select buckets. After admission, guard
work is constant-size scalar validation.

A miss follows one transaction:

1. resolve and retain the input and dependency IDs needed for the work, then release the
   state borrow;
2. prepare all variable capacity, output ownership, and bounded-retirement liability;
3. run compiler work without holding a cache lock or mutable database borrow;
4. poll cancellation and revalidate the exact input revisions;
5. publish with infallible moves into already prepared capacity.

Failure, cancellation, or panic before step 5 leaves the previous cell and published session
unchanged. An orderly replacement meters retirement of the displaced owner. Admission made
before an owner exists covers abnormal destruction after a sticky stop. Cache hits retain
only an already published owner and replay its recorded exclusive phase bills through the
request ledger.

Every variable-sized arena, bucket, free-list, root-set, and cache allocation is charged
before fallible reservation. Every fixed owner is charged before construction. Temporary
formatter, merge, project, and REPL users receive a private scoped root whose guard releases
it on success, error, cancellation, or panic. Long-lived sessions own a database root ID,
avoiding a self-referential Rust lease. Owner counts, logical capacities, live roots, and
cache cells are observable to retention tests. Final database destruction traverses only
admitted application-owned records.

Three disciplines bound what "own the spine" licenses.

**One cell, not a framework.** The spine is the suspending-scheduler, verifying-trace point
of the scheduler-by-rebuilder space that *Build Systems a la Carte* (ICFP 2018) sets out
(`cited`), which is the same point Shake and rustc's query system occupy. Its correctness
statement is that paper's Definition 3.1, specialized to these cells: for every input cell
the published value is the one the session was given, and for every derived cell the value
equals what recomputing that phase against the published store produces. That statement is
written before the code, and no other point in the space is implemented "in case".

**The memory model is untyped memory, not a collector.** Budget, charge before allocating,
watermark the charge, and revoke through an owner, after the seL4 kernel's untyped
capabilities (`cited`). Dependency edges are charged like every other owner: Salsa retaining
memo entries and never evicting dependency information is precisely the behavior this model
must not reproduce.

**The language keeps the spine small.** Wizzy has explicit module signatures and no
inference across definition boundaries, so the invariant that checking inside a body never
invalidates global derived data is a property of the language rather than a firewall query.
Incrementality is added where a measurement demands it, not routed through by default.

The public `RootDatabase`, `Session`, request-taking APIs, `QueryCounts`, diagnostics, edit
preparation and publication, and frontend results keep their contracts. This changes no
Wizzy program, syntax, type rule, runtime behavior, portable artifact, or tool protocol.

**`query fn` is not a prerequisite.** ADR-0035's language feature and this private
implementation are independent, as that record's own consequences already state. The M4
compiler is written in the language level the Foundation Baseline declares
([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)), and the self-hosted
spine is ordinary Wizzy at that level. Whether it later expresses its cells with `query fn`
and `Source<T>` is a question for ADR-0035's own scheduling, and it changes nothing here.

## Rejected

- **Salsa plus a logical ownership mirror.** The mirror cannot observe or reserve private
  claim maps, dependency storage, input pages, memo boxes, or deleted memo entries before
  they allocate, and cannot remove them afterwards.
- **A vendored Salsa fork.** It would make unstable generic query-engine internals part of
  the compiler's trusted maintenance surface, to retain four fixed frontend phases and one
  whole-program query, and it would still not cross the M4 closure.
- **Keeping Salsa and recording the lifecycle gap as a limitation.** This is the cheapest
  option and it fails where it matters: G-024 is a dependency of G-046, which is the door to
  the remaining language surface, so the Foundation Baseline would rest on a bounded-failure
  claim with no evidence behind it.
- **Clear outputs through LRU and recreate the database periodically.** LRU retains shells,
  periodic recreation invalidates useful alternate inputs, and final destruction remains an
  unbounded hidden operation.
- **Recompute every query.** This would discard the accepted editor invalidation behavior and
  move G-028 farther away.
- **A second public database or cache API.** One exclusive owner already serves batch, editor,
  formatter, LSP, and MCP callers; another surface would create two authority paths for the
  same state.

## Interactions

- **Compiler limits (G-024):** input, phase, check, replacement, cancellation, and final
  destruction owners become application-visible and bounded. The retained memory and fuzz
  gates remain required before G-024 is held.
- **Incremental refinement (G-028):** the current program cell deliberately remains the
  whole-program checker boundary. Definition-level cells may replace it only when G-028's
  dependency and equivalence evidence lands; the input and phase ownership model remains.
- **Tooling:** editor revisions, prepared updates, discarded candidates, speculative
  databases, and query counts keep their existing behavior.
- **`query fn`:** ADR-0035's future language feature is unchanged. Its language-level memo
  semantics do not depend on the compiler's private implementation.
- **Self-hosting:** ADR-0127 already places the query service inside the closure, so the
  spine is rewritten in Wizzy at M4 either way. This decision changes what is carried across
  that rewrite from a third-party engine's undocumented behavior to a specification this
  repository wrote.
- **Theory track:** the incremental-equals-batch theorem ADR-0029 opened is stated over Wizzy
  Core and gates nothing, and its status does not move. What changes is that the artifact a
  future argument would be about becomes one this repository specifies. Its engineering form,
  that a reused result equals what a fresh batch check computes, is already G-028's
  acceptance.
- **Memory, effects, authority, concurrency, native and component boundaries:** none.
- **Compatibility:** this lands during greenfield incubation. ADR-0126 excludes cache and
  compiler data structures from source compatibility, so no migration epoch or targeted
  diagnostic is created.

## Migration status

Replace the private spine in dependency order: establish generational arenas, metered
interning, free lists, roots, and exact identity tests; migrate source, module, target, role,
and phase accounting to scalar IDs; implement lex, parse, lower, and analyze cells; implement
the program cell after the whole-program output has a complete producer and retirement
contract; migrate `Session`'s active/spare root transaction; migrate one-shot formatter,
merge, REPL, and project helpers to scoped roots; remove Salsa and its characterization
tests; then run the public incremental, cancellation, retention, compiler-budget, fuzz,
documentation, and full workspace gates. No public compatibility migration is involved.

## Acceptance

- Cold, warm, no-op edit, changed edit, broken edit, and revert results match fresh
  compilation; existing query-count deltas remain exact.
- Cache construction and replacement have success, ordinary failure, cancellation, panic, and
  one-unit-short tests. None publishes partial state.
- Alternating edits, prepared-and-discarded candidates, refused edits, cancelled edits, file
  cycling, and buffer open/close produce no positive slope in owner count, logical capacity,
  or live bytes while project size is fixed.
- Stale generations refuse with `compiler-invalidated`; forced fingerprint collisions use
  metered byte equality; warm validation after admission is independent of source length.
- A database exposes text, source, module, program, role, root, cache-cell, bucket,
  free-list, and logical-capacity counts. Every dimension is exercised, every retained output
  is released at destruction, and the active/spare bound is asserted through the public
  `Session` path.
- Generated compiler-budget cases retain deterministic usage and typed refusal. The
  source-bound memory ceiling and compiler-budget fuzz target pass at the final revision.
- `cargo fmt --all`, strict all-target Clippy, the complete test suite, documentation tests,
  the site check, and the generated agent-reference check are clean.

## Rationale

The compiler has four ordered frontend phases and one current whole-program boundary, and the
code says so: three inputs and five tracked functions. Representing those shapes directly
makes ownership, invalidation, cancellation, and retirement visible in the same code that
defines their contracts. It also preserves the useful architectural part of ADR-0018, that
every frontend calls the same incremental queries. The new evidence reopens only the named
library choice, because that library's hidden lifecycle prevents the G-024 contract from
being implemented through its public API.

The practice supports it. Of the production compilers surveyed, rustc, Roslyn twice, Swift's
request evaluator, Kotlin, TypeScript, and Skip all built bespoke incremental machinery;
rust-analyzer is the one adopter of a general framework. rustc declined Salsa though the same
author drove both, citing dynamic dispatch on every call including cache hits, and arena
coupling, because an engine that owns its own storage cannot hand out the caller's
arena-allocated references. That is the same ownership problem G-024 meets from a different
direction. The published correctness results for this class of engine are `mechanized`
(`cited`: Nominal Adapton, OOPSLA 2015; Forward Build Systems Formally, CPP 2022; Incremental
Bidirectional Typing via Order Maintenance, OOPSLA 2025), and each is about an engine
specified by its authors. A theorem does not require owning the code, it requires owning the
specification, and here those coincide: there is no Salsa specification to assume, twenty
releases in eighteen months would invalidate one, and policy constants leak into observable
behavior.

Four costs are accepted rather than argued away. Salsa carries years of hardening, including
parallel query execution, backdating, durability tiers, per-component cycle fixpoints,
accumulators, and interned reclamation, and a poor reimplementation of those is worse than
using it. The query architecture is itself contested, and the strongest form of that critique
is a reason to keep the spine small rather than to keep Salsa. No compiler has been shown to
budget its own allocation, so the requirement driving this carries risk of its own,
independent of the engine. And rustc's per-query controls accreted from measured problems, so
a spine designed before those problems appear will have some wrong controls; the three
disciplines above exist to keep that surface small enough to change.

## Revisit if

Reconsider a query framework if a stable release exposes fallible reservation for all input,
claim, dependency, revision, memo, and replacement state; supports deletion and bounded drain
of inputs and memo shells; reports every retained owner and capacity; emits events before
state mutation; and passes this repository's cancellation, edit/revert, retention,
allocation-failure, and final-destruction gates without an application mirror. Reconsider the
scope of the spine if a measurement shows the whole-program cell is not the boundary G-028
needs, or if the owned spine grows a second scheduler or rebuilder, which would mean it has
become the framework this record refused to build.
