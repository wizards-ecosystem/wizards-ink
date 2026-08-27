# Research: Runtime, VM Architecture, and Cross-Backend Determinism

Date: 2026-08-23 · Status: findings adopted via
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[design/concurrency.md](../design/concurrency.md),
[design/compiler-architecture.md](../design/compiler-architecture.md),
[spec/03](../spec/03-types.md)

> Later correction: the canonical-NaN proposal in sections A.6, B.6, and C is historical.
> [ADR-0058](../decisions/0058-float-is-total.md) supersedes it: Wizzy `Float` admits
> neither NaN nor Infinity, and an operation that would produce either panics.

## A. Findings

### 1. Green-thread runtimes

**Go (GMP)**: goroutines multiplexed onto OS threads via logical processors with local
run queues + work stealing; cooperative safepoint preemption plus (since 1.14) SIGURG
async preemption for >10ms loops; abandoned segmented stacks (hot-split problem) for
contiguous copying stacks (2KB minimum), possible only because Go precisely tracks stack
pointers. **BEAM**: purely reduction-counted — 4000 reductions per process, ~1 per call;
tail-call-only loops mean *every* loop hits the counter; perfect preemption, zero
signals; long native code needs dirty schedulers. **Java Loom**: JDK-21 monitor pinning
collapsed throughput until JEP 491 (JDK 24) — lesson: any place suspension is forbidden
becomes a landmine; keep only FFI frames. ScopedValues replaced ThreadLocals — dynamic
scoping composes with structured concurrency (relevant to capability passing). **Rust's
removal (RFC 230)**: green/native abstraction wasn't zero-cost; segmented stacks slow;
FFI can't run on small movable stacks. The lesson for a language *keeping* them: a
bytecode VM owns its stacks and can relocate them (Rust couldn't); FFI runs on native
stacks, dirty-marked. **corosensei** is the state-of-the-art Rust stackful-coroutine
crate — needed only for host-reentrancy edges, because **VM guest frames live on
heap-allocated value stacks: a green thread is plain data and a context switch is
returning to the scheduler loop** (BEAM's architecture; trivially portable to Wasm).

### 2. Structured concurrency hard edges

**Trio nurseries** (reference semantics): scope never exits until all children finish;
unhandled child exception cancels siblings, waits, re-raises; concurrent failures
aggregate into an ExceptionGroup; cancellation is level-triggered, delivered at
checkpoints. **Kotlin supervisorScope**: downward-only cancellation — a later variant,
not the default. **Swift task groups**: strictly cooperative cancellation — a spinning
pure loop is *never* cancelled (the trap fuel-based preemption escapes);
`withTaskCancellationHandler` for out-of-band teardown; implicit cancel+await of
unawaited children at scope exit.

### 3. Bytecode VM architecture

**Register vs stack**: the VM Showdown study — register VMs execute ~46% fewer
instructions for ~26% larger code; Lua 5 moved stack→register for this;
**wasmi 0.32 translated stack-based Wasm into an internal register IR and got major
speedups** — the strongest modern evidence. Python 3.11's adaptive specialization and
inline caches solve *dynamic-language* problems — mostly irrelevant to a statically
typed, type-specialized ISA (`add.i64`). **Dispatch in Rust**: no computed goto, no
stable tail calls (`become` = RFC 3407, nightly); fast interpreters use a
carefully-structured `loop+match` (LLVM emits a decent jump table), with tail-call
dispatch behind an abstraction when stabilized (measured 1.4–2× wins). **Value
representation**: NaN-boxing serves dynamic languages; for Wizzy it buys little, costs
int range, and is hostile to COW heap payloads — 16-byte tagged enum in v0.1, untyped
8-byte slots with types-compiled-into-opcodes in v0.2.

### 4. Wasm backend reality (2026)

JSPI: Phase 4, shipped Chrome, Firefox flagged — JS-promise interop only.
Stack-switching (WasmFX): Phase 3, Wasmtime implementation, Chrome origin trial,
plausibly browsers late 2026 — *the* general green-thread mechanism. Asyncify: works
everywhere, ~50% overhead on instrumented paths. WasmGC: shipped everywhere but wrong
model for RC+reuse. **Key: the VM-compiled-to-Wasm backend needs nothing — tasks are
heap data.** Only direct-AOT needs a mechanism (Asyncify → stack-switching). WASI 0.2
component "worlds" are literal capability manifests — compile Wizzy capability
requirements into the component world so the host sandbox *is* the language-level
capability set.

### 5. Cranelift (2026)

Wasmtime/Wasmer production; rustc backend distributed in nightly; ~2% behind V8, ~14%
behind LLVM-class backends at ~10× faster compiles. Cranelift deliberately does no
aggressive mid-level optimization — **all RC elision/reuse/borrow inference must happen
in WIR-M before lowering** (Perceus is a source-compiler-side transform in Koka too).
Division of labor confirmed; also keeps semantics identical across backends since RC
behavior is decided once, upstream.

### 6. Deterministic cross-backend semantics

Floats: SSE2/Wasm/AArch64 arithmetic is IEEE-deterministic; the hole is **NaN bit
patterns** (Wasm makes payloads nondeterministic; Wasm's deterministic profile +
Wasmtime's NaN canonicalization exist for this). Never auto-contract FMA; ship one math
library. **Map ordering**: Python guaranteed insertion order in 3.7 (compact dict made
it free); JS Map is insertion-ordered by spec; Go randomizes to protect *implementer*
freedom — the opposite of Wizzy's identical-semantics pledge.

### 7. Tree-walker that isn't throwaway

Sampson's "Flattening ASTs": arena-stored nodes addressed by u32 indices — ~2.4×
interpreter speedup from locality, and a flattened postorder typed AST *is already half
a bytecode*. Environments as flat per-frame slot vectors resolved at check time (locals
→ slots — this *is* the VM's register/frame model). Execution as an explicit loop or
with a recursion guard, easing the jump to explicit frame stacks (which is also what
makes green threads and preemption possible).

## B. Cracks found — undefined semantics, now specified

1. **Preemption**: fuel-based, BEAM-style — budget ≈4000 reduction units; fuel checks on
   call entry and loop back-edges only; exhaustion = yield. Builtins/FFI declare cost or
   run dirty. The tree-walker implements the same counter at the same points.
2. **Cancellation**: a flag delivered as `Cancelled` at every suspension point *and*
   every fuel check — Wizzy loops are cancellable even when pure (superior to
   Swift/Kotlin). Level-triggered (Trio); observable for cleanup but propagates on scope
   exit; FFI calls are not cancellation points (delivered on return).
3. **Two children fail**: Trio semantics — first failure cancels siblings, scope waits
   for all, one error re-raises, several aggregate into `ErrorGroup` ordered by spawn
   order (deterministic, not racy completion order); `Cancelled` results of siblings are
   swallowed by the cancelling scope.
4. **Cleanup**: within a task, cancellation runs cleanup in reverse declaration order
   inside a **cancellation-shielded region with its own fuel** (a cancelled task can
   still flush/close; a nested timeout may bound it).
5. **Map iteration order**: **insertion-ordered, guaranteed** — the only order identical
   across all backends by construction, reproducible, near-zero cost (dense entries +
   index table), value-semantics friendly. Updating a key keeps its position;
   remove-then-reinsert moves to the end.
6. **NaN**: language-wide deterministic profile — every NaN-producing operation yields
   the positive canonical NaN; native backends canonicalize at observation points
   (bitcast, hash, serialization).
7. **Channel + cancellation**: sends/receives abort without partial effect — atomic
   handoff; cancellation never corrupts a channel.

## C. Recommendations (adopted)

Register-based VM (Lua-5/wasmi-style), function-local register frames on a contiguous
per-task value stack, type-specialized opcodes, no NaN-boxing, no inline caches;
`loop+match` dispatch with a nightly-gated tail-call path; green threads as plain data
with heap VM stacks (corosensei only at host-reentrancy edges); single-threaded scheduler
in v0.2, GMP-style work stealing later; fuel preemption + Trio cancellation semantics as
specified; VM-on-Wasm first, direct-AOT-Wasm gated on stack-switching; Cranelift at
v0.4 with all memory optimization upstream in WIR-M; insertion-ordered maps and
canonical NaN as language guarantees; v0.1 tree-walker built on flattened arena AST +
slot-resolved environments so it carries into the VM.

## D. Sources

[Go scheduler](https://nghiant3223.github.io/2025/04/15/go-scheduler.html) ·
[BEAM Book — Scheduling](https://github.com/happi/theBeamBook/blob/master/chapters/scheduling.asciidoc) ·
[JEP 444](https://openjdk.org/jeps/444) · [JEP 491](https://openjdk.org/jeps/491) ·
[Rust RFC 230](https://rust-lang.github.io/rfcs/0230-remove-runtime.html) · [corosensei](https://github.com/Amanieu/corosensei) ·
[njs — Notes on structured concurrency](https://vorpus.org/blog/notes-on-structured-concurrency-or-go-statement-considered-harmful/) · [Trio docs](https://trio.readthedocs.io/en/stable/reference-core.html) · [SE-0304](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0304-structured-concurrency.md) ·
[VM Showdown](https://static.usenix.org/events/vee05/full_papers/p153-yunhe.pdf) · [Lua 5.0 implementation](https://www.researchgate.net/publication/220349489_The_Implementation_of_Lua_50) · [wasmi v0.32](https://wasmi-labs.github.io/blog/posts/wasmi-v0.32/) · [RFC 3407](https://github.com/rust-lang/rfcs/pull/3407) ·
[JSPI vs Asyncify](https://loke.dev/blog/wasm-jspi-async-integration) · [WasmFX in Wasmtime](https://effect-handlers.org/talks/wasmfx-waw2025.pdf) · [Wasmtime deterministic execution](https://docs.wasmtime.dev/examples-deterministic-wasm-execution.html) ·
[Cranelift vs LLVM](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/docs/compare-llvm.md) · [production-ready goal](https://rust-lang.github.io/rust-project-goals/2025h2/production-ready-cranelift.html) ·
[Why Go maps are unordered](https://thecodinggopher.substack.com/p/why-gos-maps-are-unordered-on-purpose) ·
[Sampson — Flattening ASTs](https://www.cs.cornell.edu/~asampson/blog/flattening.html)
