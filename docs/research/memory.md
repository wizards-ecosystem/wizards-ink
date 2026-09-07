# Research: Memory — Round 2 Deep-Dive on the Chosen Engine

Date: 2026-08-23 · Status: findings adopted via
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[design/memory.md](../design/memory.md)

> **Later correction:** [ADR-0032](../decisions/0032-shared-acyclic.md) supersedes the
> `Weak`/debug-cycle-detector conclusion in §A.6, adopted item C.7, the debug root-index
> header field, and checklist step D.11. The current design enforces `Shared` acyclicity
> and has no weak reference, detector, or collector.

> **Correction, 2026-09-07:** the frame-limited reuse paper cited below appeared at ICFP
> 2022 (PACMPL 6, ICFP), not OOPSLA 2022; the algorithm adopted and the conclusion drawn
> from it are unchanged
> ([frontier integration](frontier-review-integration-2026-09-07.md#source-verification)).

## A. Findings

### 1. Perceus in practice — what Koka changed post-2021

**Original Perceus reuse was fragile and could blow up peak memory.** "Reference Counting
with Frame-Limited Reuse" (Lorenzen & Leijen, OOPSLA 2022) states prior reuse analysis
was "fragile with respect to small program transformations, or can cause an arbitrary
increase in the peak heap usage" — a reuse token could keep a dead cell alive across a
call frame of unbounded lifetime. The fix, **drop-guided reuse**, runs plain Perceus
first, then derives reuse *from the actual drop instructions*; it is provably
frame-limited and finds *more* reuse. **Implement drop-guided reuse from day one; skip
the 2021 algorithm.** **FIP** (ICFP'23, "FP²: Fully in-Place") adds `fip`/`fbip` checked
annotations: functions provably running with zero (de)allocation. Known pathologies:
shared substructures silently degrade reuse to allocation (RC > 1 at drop = no token);
borrow inference remains heuristic/roadmap in Koka and is in tension with reuse (borrowed
values can't donate tokens); TRMC (tail-recursion-modulo-cons) was needed for `map`-like
functions to reach C++ speed.

### 2. Swift's decade of ARC+COW pain — top 5 lessons

1. **The uniqueness check must see the true count** — Swift passes the buffer `inout`
   into `isKnownUniquelyReferenced` because a normal argument pass adds a temporary
   retain and falsely reports shared. No hidden +1 at the check site is a *compiler
   invariant*.
2. **Retain/release churn comes from ownership-convention mismatches** at abstraction
   boundaries — SE-0377's `borrowing`/`consuming` exist to pin conventions. Default
   loop-invariant reads to borrowed.
3. **Exclusivity is the soundness foundation of COW-during-inout** — refcount==1 →
   mutate-in-place is only sound because no alias can be read mid-mutation; escaping
   closures capturing `inout` must be banned (Wizzy already does).
4. **Nested mutation needs yield-once coroutines or equivalent** — `d["k"].list.push(x)`
   under plain get/set copies out and back at *each* level, and the copied-out temporary
   makes RC==2, forcing a spurious COW clone. Swift's `_read`/`_modify` (now SE-0474) fix
   this. Biggest single COW footgun.
5. **Accidental copies need diagnostics, not folklore** — a decade of Swift blog posts
   exists because copy sites are invisible in source. Ship implicit-copy warnings and a
   "why did this COW-clone?" profiler event from v1.

### 3. Thread partitioning, biased RC, and green-thread migration

**Lean 4**: objects partitioned single-threaded (non-atomic RC) vs multi-threaded
(atomic); promotion is `lean_mark_mt`, a one-way eager graph walk at share points; each
object promoted at most once; cost proportional to reachable single-threaded objects.
**Biased RC** (PACT'18) and **Python 3.13 free-threading** (PEP 703: biased counts,
immortal objects, deferred RC) are alternative de-atomization schemes.

**The migration analysis:** non-atomic RC is sound iff no two OS threads ever touch the
same count concurrently *with happens-before between successive accessors*. Green-thread
migration under work stealing does **not** break this — the confinement unit was never
the OS thread: every correct work-stealing scheduler establishes a release/acquire edge
at park/steal/resume, and a green thread's confined objects travel with it. **But the ADR
wording must change to green-thread confinement, and the scheduler handoff fence becomes
a load-bearing, TSan-tested memory-model obligation.** What migration *does* break:
**biased RC** (bias keyed to OS-thread ID — every post-migration op hits the slow path;
reject it) and **the allocator** (alloc-thread ≠ free-thread becomes routine → needs
mimalloc-style cross-thread delayed free; mimalloc is Koka's allocator). Worth stealing
from Python regardless: **immortal counts** (sentinel RC, ops are no-ops) for interned
strings, type metadata, compile-time constants — freely shareable with no promotion.

### 4. `inout` + RC without count churn

Model `inout` as **ownership threading**: compile `f(&x)` as `x = f(x_owned)` — moves are
free, the value arrives owned and typically unique, and drop-guided reuse turns
deconstruct+reconstruct into in-place mutation (how Lean's `Array.set` is O(1)). For
nested lvalue paths (`a.b[i].c`): Swift settled on yield-once coroutines after ~7 years;
for a bytecode VM the equivalent-and-simpler design is a **uniquify-chain** opcode
sequence — walk the path, COW-clone any non-unique hop once, then yield a raw interior
pointer valid for the exclusivity-protected mutation. Build that first.

### 5. Deep-drop pauses and recursive-drop stack overflow

Rust's `Drop` recursion overflows at ~300k depth (rust-lang/rust #58068, essentially
unfixed). VM answer Rust can't use: **use the dead objects themselves as the worklist**
(pointer-reversal / freed-memory link list) — O(1) auxiliary space, no overflow. For the
10M-node *pause*: per-green-thread deferred-free queue drained N objects per scheduler
tick, threshold-triggered so small drops stay eager (preserving garbage-free promptness
and reuse tokens).

### 6. Weak refs + debug cycle detection (historical; superseded by ADR-0032)

Nim ORC: potentially-cyclic objects reserve a header root-index slot → O(1)
register/unregister; collection is Bacon-Rajan/Lins trial deletion over candidates only;
the `{.acyclic.}` pruning is "crucial" for performance. Wizzy's candidate set is tiny by
construction (`Shared<T>` cells only): register only those, trial-delete on
watermark/interval in debug builds, sweep at exit and report each cycle with allocation
backtraces. Compiled out in release; ORC-style collector stays the escape valve.

### 7. Wasm reality check (2025-2026)

Wasm 3.0 completed Sept 2025 (GC, EH, tail calls). **WasmGC is mature but cannot host
Wizzy's design** — tracing object model, no interior pointers, no refcounts, no
drop-on-unique reuse. Use **RC in linear memory** (mimalloc-class allocator ~KBs; same
engine as native — a feature). **Stack-switching**: Phase 3, native in Wasmtime, no
browser. **JSPI**: Phase 4, shipped Chrome/Firefox — async JS interop only, not M:N
threads. Go ships goroutines on Wasm via its own state-machine scheme; TinyGo uses
Asyncify (~1.3x mean slowdown). **Decisive**: a bytecode-VM-on-Wasm needs none of this —
green threads are heap objects in linear memory and the interpreter switches its own
frames. Only AOT-compiled-Wizzy-to-Wasm waits on stack-switching.

## B. Cracks found

1. "Thread-confined = non-atomic" mis-specified → **green-thread confinement** + scheduler
   happens-before contract, TSan-tested.
2. Biased RC must be **explicitly rejected** (incompatible with migration).
3. **Allocator coupling missing** from the ADR: cross-thread delayed free required.
4. "Atomic promotion as later optimization" underspecified — eager `mark_mt` is
   irreversible poisoning; the real later-optimization is **move-on-send**.
5. Shared substructures silently defeat reuse → needs observability tooling.
6. Recursive drop overflows unless **iterative from day one**.
7. AOT-Wasm green threads have no shipped browser primitive yet (VM backend unaffected).

## C. Refinements adopted (into ADR-0010 via ADR-0018)

1. Green-thread confinement wording + handoff fence contract + TSan stress suite.
2. Drop-guided frame-limited reuse (OOPSLA'22) specified; original Perceus reuse
   superseded.
3. Channel-send ladder: unique root → **move** (zero copy, zero atomics); else deep-copy;
   `mark_mt` promotion only at `Shared<T>`/actor-state construction.
4. Immortal counts for interned strings, metadata, constants.
5. `inout` = ownership threading in the IR + uniquify-chain for nested paths.
6. Iterative drop (freed-objects-as-worklist) + budgeted deferred-free queue.
7. **Superseded by ADR-0032:** the proposed debug cycle detector and weak-reference
   fallback are not part of Wizzy.
8. Tooling as design requirement: implicit-copy warnings, COW-clone profiler events,
   `unique`/`fip`-style assertion annotation.
9. Wasm: RC-in-linear-memory always; VM-on-Wasm green threads free; AOT-Wasm gated on
   stack-switching with Asyncify as documented fallback.

## D. Ordered implementation checklist (VM memory engine)

1. mimalloc-style allocator w/ cross-thread delayed free; header: RC word (immortal
   sentinel + ST/MT bit) + type tag.
2. Non-atomic RC ops + `is_unique` intrinsic; immortal constants.
3. Iterative drop; per-type drop specialization.
4. Perceus insertion (owned/borrowed, precise dup/drop) — garbage-free baseline + RC-op
   counters.
5. Drop-guided reuse + reuse/reset opcodes; verify frame-limited behavior on
   rbtree/map benches.
6. COW collections on `is_unique`; uniquify-chain opcodes; exclusivity in the verifier.
7. Green-thread scheduler with documented release/acquire handoff; TSan suite forcing
   migration.
8. Channels: unique-move fast path, deep-copy slow path.
9. Deferred-free queue with pause budget.
10. Borrow inference (elide dup/drop on read-only params).
11. `Shared<T>` (atomic) + `mark_mt`; reject every payload whose transitive shape or
    hidden captures can form a back-edge.
12. Wasm build of the VM; later stack-switching experiment on Wasmtime.

## E. Sources

[FP² fully in-place](https://www.microsoft.com/en-us/research/wp-content/uploads/2023/07/fip.pdf) ·
[Frame-limited reuse](https://dl.acm.org/doi/10.1145/3547634) ·
[Perceus](https://xnning.github.io/papers/perceus.pdf) ·
Swift: [isKnownUniquelyReferenced deep-dive](https://blog.jacobstechtavern.com/p/cow2llvm-the-isknownuniquelyreferenced), [SE-0377](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0377-parameter-ownership-modifiers.md), [SE-0474](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0474-yielding-accessors.md), [predictability roadmap](https://mjtsai.com/blog/2021/12/23/roadmap-for-improving-swift-performance-predictability/) ·
Lean 4: [RC reference](https://lean-lang.org/doc/reference/latest/Run-Time-Code/Reference-Counting/), [object.cpp](https://github.com/leanprover/lean4/blob/master/src/runtime/object.cpp), [Counting Immutable Beans](https://arxiv.org/pdf/1908.05647) ·
[Biased RC PACT'18](https://iacoma.cs.uiuc.edu/iacoma-papers/pact18.pdf) · [PEP 703](https://peps.python.org/pep-0703/) ·
[Nim ORC](https://nim-lang.org/blog/2020/12/08/introducing-orc.html) ·
[rust #58068](https://github.com/rust-lang/rust/issues/58068) ·
Wasm: [3.0 announcement](https://webassembly.org/news/2025-09-17-wasm-3.0/), [stack-switching explainer](https://github.com/WebAssembly/stack-switching/blob/main/proposals/stack-switching/Explainer.md), [V8 JSPI](https://v8.dev/blog/jspi), [WasmGC porting](https://v8.dev/blog/wasm-gc-porting), [TinyGo asyncify](https://github.com/tinygo-org/tinygo/issues/1101), [golang/go #65178](https://github.com/golang/go/issues/65178)
