# Memory management

Wizzy reclaims memory with reference counts the compiler inserts and then removes where it
can: there is no tracing collector, no cycle collector, and no lifetime syntax.

The same count answers whether a value is uniquely held, which is what lets a
copy-on-write value be updated in place. This page records the decision, the research
behind it, the engine as designed, what is built today, and the native benchmark comparison.

Decision: [ADR-0010](../decisions/0010-memory-optimized-rc.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md),
[ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md),
[ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md), and
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
after the [memory research](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/memory.md). The design includes later multicore
and shared-state work; [STATUS.md](../../STATUS.md) owns the implementation boundary.

## The decision in brief

Wizzy uses **precise, compiler-inserted reference counting** (the Lean 4 / Koka "Perceus"
engine) under its Swift-like value-semantics surface. Counts are **non-atomic by
default** because values are **green-task-confined**.

Today's scheduler runs on one OS thread, so nothing migrates and the runtime does not rely
on the multicore contract. The multicore design keeps non-atomic counts sound under
work-stealing migration through a happens-before edge at the scheduler's park, steal and
resume handoff; that is an obligation of G-093, `specified` and neither built nor tested
([engine design](#engine-design)).

Crossing a channel **moves** a uniquely-held value (zero copy, zero atomics). An aliased
value is shared copy-on-write in today's runtime, and the multicore design deep-copies it.
Only `Shared<T>`/actor construction atomically promotes an object graph, and neither has
shipped.

The compiler removes count operations through borrow and last-use inference and applies
**drop-guided, frame-limited reuse analysis** (the ICFP 2022 algorithm, the original
2021 Perceus reuse is explicitly superseded; it could inflate peak memory unboundedly):
when a value is provably uniquely referenced, "functional" updates compile to in-place
mutation. The same refcount answers copy-on-write's "am I unique?" question, so one
mechanism serves reclamation, COW, in-place optimization, and deterministic release of
backing storage. Programmers do not manage reference counts or annotate lifetimes.
Parameter modes declare whether a call takes its argument by value, reads it, or updates it.

## Why reference counting

**One counter answers four questions.** Freeing memory, COW uniqueness checks,
reuse/in-place mutation, and deterministic storage reclamation all read it. A tracing GC
would need refcounts rebuilt anyway just for COW. Resource `close` follows the typed
owner and drop plans described in [resources.md](resources.md), including when the
runtime retains temporary aliases beside the owner.

**Deterministic last-use frees.** A value is released at its last use, at a point the
compiled program fixes rather than a collector's schedule, and the programmer writes no
`free`.

**No lifetime annotations.** The 2025 State of Rust survey reports 41.6% of *current users*
worried about complexity (`cited`). Lobster uses Rust-grade lifetime analysis as an
invisible optimizer rather than a gatekeeper and reports about 95% of RC operations elided
(`cited`). Wizzy has not measured its own elision rate against that figure.

**No collector pauses, safepoints or write barriers.** Reference counting needs none of
them, so the green-task scheduler has none to work around; Lean 4's two-mode
(non-atomic/atomic) split is the production precedent (`cited`).

**A fit for WebAssembly, by design.** No Wasm backend is built
([compiler architecture](compiler-architecture.md#wasm-components-run-wasm-is-not-emitted)). RC is
plain loads/stores in linear memory, with no shadow stack, and **never WasmGC** (a tracing
object model with no interior pointers, no refcounts, and no drop-on-unique reuse, so it
cannot express this engine). A VM compiled to Wasm would need nothing else from Wasm at
all: green tasks are heap data the interpreter switches itself. Only an ahead-of-time Wasm
backend would wait on the stack-switching proposal (Wasmtime has it natively), with
Asyncify as the fallback at a reported ~1.3× slowdown (`cited` in
[research/memory.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/memory.md)).

## Candidates considered

| Candidate | Verdict |
| --- | --- |
| **Optimized RC + reuse** (Lean 4, Koka, Swift surface, Nim ARC, Lobster) | **Chosen.** |
| RC + day-one cycle collector (Nim ORC) | Rejected by ADR-0032: cycles must be unrepresentable, not collected. |
| Per-task tracing heaps (Erlang/BEAM, Pony ORCA, MPL) | Strong latency isolation, but loses deterministic frees, complicates Wasm, and still needs uniqueness bits for COW. Its confinement of data to a task is adopted *inside* the RC design. |
| Rust-style ownership (even inferred, à la Mojo) | Rejected: Mojo shows users still confront ownership concepts at API boundaries, which Wizzy rules out. |
| Vale generational references, ASAP static deallocation, interaction nets | Watched; no production evidence yet. |

## Cycles

Under pure value semantics a value cannot contain itself: its heap structure is a DAG,
which reference counting reclaims completely. [ADR-0032](../decisions/0032-shared-acyclic.md)
supersedes the earlier `Weak` and debug-detector plan. `Shared<T>` must be acyclic by type;
Wizzy has no weak reference, debug cycle detector, or cycle collector.

[ADR-0071](../decisions/0071-identity-payloads-require-data.md) closes every shipped
identity-owned route with one structural law, which
[ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md) states as
`Transfer`. Channel messages and task results cannot contain functions, tasks, channels,
or values that contain them; a resource of transferable parts may cross, by move, and a
move has exactly one owner, so the store's edge to it is never a share. Immutable
aggregates and escaping closures may capture older identities, and spawning does the
same; all such construction edges point backward in creation order. Values installed
later behind a published identity are `Data` or moved, which is why channel messages,
task results, and future `Shared<T>` or actor state cannot carry an identity back. A
non-escaping closure may share a cell only for its synchronous call and cannot be stored
or returned. Creation order therefore remains a topological order for the language heap.
Identity-rich and cyclic structure lives in an owned graph domain with typed generational
handles ([ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md)), a third
route beside the refused collector and the regions that remain not taken. A domain retires
as one owned value; the physical reclamation of its payloads is a drain like every other
and keeps the per-turn bound of
[ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md). Its
surface and laws are fixed in [Graph domains](#graph-domains) below.

## Graph domains

A graph domain is an `Arena<T>`: one value that owns a set of slots, read and written through
handles. This section is the design fixed at M3 by
[ADR-0206](../decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md).
It is `specified` and not built: the types arrive as prelude types at M6 with G-096, and the
specification describes them only then. The compiler's route until then is
[ADR-0207](../decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md).

**A handle is a checked position.** `Handle<T>` is three `Uint32` values: the tag of the domain
that issued it, a slot and a generation. The tag is an argument the program chooses,
`Arena<Symbol>(tag: 7)`, and 0 when omitted. A handle is live in a domain when the tags are
equal, the slot exists, and the slot is live at the handle's generation; every access checks the
three in that order. `get`, `contains` and `remove` answer `None`, `false` and `None` for a handle
that is not live, and `a[h]` panics naming the failed check.

| Operation | Does |
| --- | --- |
| `Arena<T>(tag: Uint32 = 0)` | An empty domain with that tag |
| `a.insert(v) -> Handle<T>` | Stores `v` in the lowest vacant slot at its current generation, or appends a slot at generation 1 |
| `a.remove(h) -> T?` | Moves the payload out and advances the slot's generation; a slot that cannot advance retires and is never reused |
| `a.get(h) -> T?` | Copies the payload out; needs `T: Copy` |
| `a.contains(h)`, `a.len()`, `a.handles()` | Liveness, the live count, the live handles in ascending slot order |
| `a[h]` | The index place, with the rules of `xs[i]`: a copy as a value, `a[h] = v`, a path, or `&a[h]` |
| `for (h, node) in a` | The live nodes in ascending slot order; consumes a linear domain |
| `Graph<N, E>(tag: Uint32 = 0)` | Two arenas, nodes and links, under one tag; links are `Link<N, E>`; `add_node`, `remove_node`, `connect`, `disconnect`, `source`, `target`, `outgoing`, `incoming`, and the places `g[n]` and `g[l]` |

`Handle` and `Link` are sealed prelude types, with no constructor, fields or patterns, and are
`Copy`, `Data`, `Transfer`, `Eq`, `Ord`, `Hash` and `Show` whatever their payload. `Arena` and
`Graph` have each trait their payloads have except `Ord`, and are linear when a payload is.

**What copies cannot tell apart.** `let b = a` copies every coordinate. A handle issued before the
copy resolves in both; a handle one copy issues afterwards does not resolve in the other unless the
other filled the same coordinate. Two copies that each insert once fill the same lowest vacant slot
at the same generation, so their handles are equal: under value semantics nothing tells the two
apart, and no pure design could. The tag separates domains the program built apart, such as a
module's symbols rebuilt for a new revision; untagged domains of one payload type share one
coordinate space.

**Why a stale handle stays stale.** Generations only advance, from 1 to 2^32 - 1, and a slot that
would pass the maximum retires. Allocation is canonical, lowest vacant slot first, so a domain's
state, and therefore its equality and its encoded slot table, does not depend on the order of
earlier removals.

**Where the work goes.** Releasing a domain's last owner retires it in one step and counts
`domains_retired`. Its slots then drain through the per-task deferred queue as a cursor, one budget
unit per occupied slot, counted in `domain_slots_reclaimed`, on scheduler turns and ADR-0140's
synthetic turns alike. A linear domain closes its live payloads in descending slot order when it is
abandoned.

**Persistence.** A domain encodes whole: its tag, then every slot with its generation and, when
live, its payload. A handle encodes as its three numbers wherever it appears. Decoding rejects a
malformed image with a path, such as a vacant slot at generation 1, and does not verify handles,
because every access checks them. A program that merges a loaded domain into a live one remaps its
handles through a `Map<Handle<T>, Handle<T>>`.

| Operation | Semantic complexity | Note |
| --- | --- | --- |
| `insert`, `remove` | O(log v), v the number of vacant slots | Plus one copy of the slot table when the domain's storage is shared |
| `get`, `contains`, `a[h]` | O(1) | A write through `a[h]` on shared storage copies the slot table once, one count per payload |
| Copying a domain | O(1) | Storage is shared until the first write |
| `connect`, `disconnect`, `remove_node` | O(degree) of the endpoints, plus `insert` or `remove` | Adjacency is kept in ascending link-slot order |
| Encoding, decoding | O(slots + payload) | Decoding a graph also checks every link's endpoints |
| Reclamation | O(slots) in total, at most the per-turn budget per turn | |

## Engine design

This section is the engine as designed, and each paragraph says where today's runtime
differs. The [implementation checkpoint](#implementation-checkpoint) describes the running engine.

**Confinement contract.** Non-atomic counts are justified by *green-task*
confinement, not OS-thread confinement: a green task's objects travel with it when
the scheduler migrates it, and the scheduler's release/acquire fence at every
park/steal/resume is a load-bearing memory-model obligation, to be verified by a TSan stress
suite that forces migration (G-093's acceptance). This binds the multicore scheduler; today's scheduler uses one
OS thread. **Biased RC is rejected** (bias keys on OS-thread identity, so every
post-migration op would hit the slow path).

**When a release happens is an optimization only where nothing can see it.** A binding holds
its value until its block ends and a by-value parameter until its function returns, while a
`read` or `inout` parameter is the caller's; a temporary goes with what takes it, so a temporary
argument is released when the callee returns and an iterated temporary when its loop ends;
values are released newest first in the same sequence that closes resources, on every way out of
a block ([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)). The one release a program can
observe is the one that retires a channel, because the channel then closes the values still
queued in it. So the engine keeps every value that may reach a channel to its lexical point and
releases every other value whenever it likes: at its last use, by moving it instead of copying
it, or by reusing its storage. A binding whose type contains `Channel<_>` is always kept, and so
is a by-value parameter or a binding a closure shares whose type may reach a channel, each by its
own register. Any other binding whose type is a function type or mentions a type parameter is
tested at its release: it is never moved or borrowed, so its value leaves its register only by
the release at its last use, which asks the value's cached answer to "reaches a channel" (two
bits of each heap object's count word, forgotten whenever `make_mut` hands out the payload for
writing), and a value that reaches one stays in a shadow register that the block's cleanup
releases; until any shadow has been filled, a block end whose only owners are shadows is one
instruction that tests one flag. The VM's unwind, call and cleanup plans name these owners with
the linear ones, and with each evaluated temporary that may reach a channel from its write to its
last use, in acquisition order, and the WIR-M verifier rejects a body whose plans
disagree with one order or leave out a held binding at any exit. Every other binding is compiled
as before.
The test is skipped while no channel is live, and a value that reaches a channel is drained whole
where it is released rather than through the deferred queue. Today's VM implements this; the
native tier compiles no body with a channel-typed binding, and runs a body with a function-typed
or generic binding natively only while no channel is live, when no value can reach one.

**The allocator is part of the model.** Migration makes alloc-thread ≠ free-thread
routine; the multicore engine requires mimalloc-style cross-thread delayed free (mimalloc
is also Koka's allocator). No migration exists today, so neither does this free path.

**Immortal counts.** As in Python 3.13, interned strings, type metadata, and
compile-time constants carry a sentinel count, so RC ops are no-ops. Today literal strings
are the immortal nodes. An immortal node is owned by one process-wide root and is never
freed
([ADR-0146](../decisions/0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)),
so it is freely shareable across green tasks and host threads with no promotion or
copying.

**Channel-send ladder.** Unique root → **move** (transfer confinement; the uniqueness
test is the same COW oracle); aliased → deep copy. The current single-threaded runtime
shares an aliased root copy-on-write instead, which separates the two sides at the first
write; the deep copy belongs to the multicore engine. Lean-style eager `mark_mt`
promotion happens *only* at `Shared<T>`/actor-state construction. Promotion is
irreversible, permanently de-optimizing a structure to atomic counts, so it is
reserved for genuinely shared data.

**`inout` compiles as ownership threading.** `f(&x)` ⇒ `x = f(x_owned)` in the IR,
moves are free, and reuse turns deconstruct+reconstruct into in-place mutation.
Nested paths (`&a.b[i].c`) walk the path, COW-clone any non-unique hop exactly once, then
mutate through a raw interior pointer under exclusivity protection: Swift's `_modify`
semantics without coroutine machinery, and without the per-level copy-out/copy-in Swift
pays on nested updates. The VM's `WritePath` instruction does this walk, and
`wzi explain-memory` reports the hops ("written through, 2 hops uniquified").

**Drop is iterative.** Recursive drop overflows the stack at real-world depths (Rust's
overflow at about 300k nodes, `cited` in [research/memory.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/memory.md)), so
last-owner destruction walks a worklist. In the design the worklist is the freed objects
themselves (pointer-reversal links in dead memory): O(1) auxiliary space. Today's worklist
is still a `Vec<Value>`, so its worst case stays O(n) until that lands. Large drops above a
threshold go to a per-task deferred-free queue drained by budget per scheduler
tick; small drops stay eager so garbage-free promptness and reuse tokens survive.

**The uniqueness check must see the true count.** No hidden temporary +1 may exist at
a COW check site (Swift's `isKnownUniquelyReferenced`-takes-inout lesson, held here as
a compiler invariant via owned/borrowed conventions).

**Observability is a design requirement.** It covers implicit-copy warnings, a "COW clone
happened here" profiler event, and a `unique`-assertion annotation (FIP-style). The profiler
event ships as the `copyOnWrite` runtime observation ([cost model](#cost-model)), and the
`large-send` warning covers one kind of implicit copy. The annotation is not built.

**The analysis is specified as inferred modes.** Under
[ADR-0023](../decisions/0023-theory-first.md), uniqueness/borrow/locality facts are stated in mode-system vocabulary (OxCaml ICFP
2024; Lorenzen's work bridges Perceus and modes), so mode-system results transfer
directly and a Perceus+modes hybrid is a core-level evolution, never a rewrite.

## Implementation checkpoint

The VM stores recursive payloads behind raw `Heap<T>` nodes with a count word, runtime
type tag, and immortal sentinel. WIR-M records Copy, Borrow and Move operands for
selected places. Lowering emits source-required Linear moves; the ownership pass
strengthens eligible copies to last-use transfers, borrows stable projections and
places releases on control-flow edges. Independent bytecode validation of live
owners, moved paths, vacancies and call-delivery state is `implemented` before and
after that pass. Reviewed source controls and corrected corpus, codec, runtime-counter
and measured-cost results are `tested` in
[the WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-09-corrected-stage-5-evidence).
Pointwise classes remain trusted typed facts, and ordered cleanup is tested separately.
Borrow inference is that pass: liveness
turns a last use into a transfer, parameters, closure cells, borrowed roots and
unwind-owned slots are protected, and a projection borrows a stable local base through a
conservative scan that stops at control flow and redefinition. A failure to infer keeps
the explicit duplicate and never rejects a program or asks for an annotation, which is the
rule [resources.md](resources.md) already states. Inferring an owner's lifetime across
helper calls, the borrows-with-lifetimes result of Brandon and others (OOPSLA 2026,
`cited`), was the bounded experiment E-5. It stopped for lack of population: of 1,863
locals seated into helper calls in 183 programs, 1,807 are already lent or moved, and two
programs have a copy a candidate could remove, against the three the criteria require
([ADR-0210](../decisions/0210-neither-borrowing-across-helper-calls-nor-closure-set-dispatch-joins-the-pass-set.md)). Dead exact-type nodes may be retained only by
the activation that released them; that frame owns and destroys its bounded pool. A literal
string is an immortal node published once per process into the literal root, which owns
it until the process exits. Every machine on every host thread that loads the same text
shares that node, and a machine keeps the handle in a literal slot, so a repeated load
neither consults the root nor writes a count. The root grows with the distinct literal
texts the process has executed and never shrinks. Dynamic strings remain counted. Immortal
literals belong to the VM backend: the tree-walking reference interpreter builds literal
text as counted strings. Last-owner destruction walks payloads iteratively, and large
drops move to a per-task queue drained in 256-value scheduler batches. Runtime
counters cover every allocation/free, retain/release, COW clone, reuse, immortal hit, and
deferred-queue level.

Native compact collections materialize through `Heap::make_mut`, so a shared backing store
detaches at the same checked COW boundary as the VM. Direct JIT append windows are restricted
to uniquely owned compact storage; release builds validate the published length/capacity,
tree pointer, handle width, and suspended register window before rebuilding Rust slices or
lengths ([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).

During VM fallback, reading a compact native integer list's length or copying an element
reads its current scalar storage directly. Direct slots and absolute borrowed-slot chains are
`tested` without a guest-list reconstruction at those two operations. Consuming element
moves still materialize their owning list, and a separate out-of-frame import probe can
still reconstruct a guest list. The [native iteration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-iteration-cost-2026-10-11.md)
separates those paths and their measured costs; it makes no general native performance
claim.

Tree import, cross-arena transfer, and materialization use explicit worklists, so runtime
value depth never consumes the parser's host-stack allowance.
Compact native task records use last-handle retirement and a reusable slot arena; an
escaping materialized task owns its result through the ordinary guest heap, and a completed
join consumes the native handle. Sequential spawn/join therefore retains storage
proportional to peak live tasks, not total spawns. Direct calls keep their register
windows in one buffer per compiled program, 256 levels deep, allocated at the program's
first entry into compiled code; a call chain that leaves
compiled code copies its windows into state-local vectors that are reused in proportion to
peak suspended depth, and a suspended call consumes the same argument window as a
synchronous call when it completes. Native map cardinality estimates
can accelerate growth only within the next geometric capacity step; they never authorize a
one-shot allocation proportional to an arbitrary key bound.

`WzList` stores shared storage plus an offset and length: slicing is O(1), observations see
only the window, shared mutation detaches the visible window, and resizing normalizes it.
`Bytes` uses the same representation over one contiguous byte buffer (`WzBytes`): a slice
shares the buffer and bumps one count, a write to a shared buffer first copies only the
written value's own window, and growing a unique window drops the bytes outside it
([ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)).

An unchanged narrow window can retain the original backing allocation after every other
view is gone. That is the direct space tradeoff of unconditional O(1) slicing in the
placeholder; it must be measured before the final collection representation chooses any
compaction threshold. The tooling reports it rather than hiding it: `wzi explain-memory`
names every slice as a window that keeps its source's storage alive, and the runtime
counters `byte_slices`, `byte_slice_retained` (the bytes outside each new `Bytes` window
that its storage held when the slice was made) and `bytes_copied` (the bytes a separating
write copied) measure it for `Bytes`. These are `implemented` and `tested` on the VM.
Native code does not yet hold a byte view; a body that touches `Bytes` runs through the
ordinary VM fallback, and call-bounded native views belong to the foreign-boundary work
(G-077).

The worklist is currently a `Vec<Value>`, not the design's dead-object pointer reversal,
so its worst-case auxiliary space remains O(n). MT promotion, cross-OS-thread delayed
free, `Shared<T>`, and executable Wasm validation stay at their stated later boundaries;
the current production scheduler deliberately uses one OS thread.

Correct counting did not by itself make the engine competitive. The first seven-workload VM
comparison was 26× to 790× Go even where counters showed zero hot-loop
allocation or near-total reuse, against a 1.5× bound the project then held. ADR-0086 consequently
moved the comparison to general native
execution. The five-sample schema-3 Cranelift comparison retained on 2026-09-02 put all
seven rows within that bound on one Windows machine, with matching checksums, exact counters, mechanically
verified native loop/recursion coverage, clean source revision, toolchain and artifact
identities, and every raw measurement. At `80cf76c` on the laptop reference machine
`cow_unique` and `green_fanout` are above 1.5 times Go in both samples
([STATUS.md](../../STATUS.md#performance-evidence)). ADR-0176 retired the bound: these numbers
are information, and the package boundary waits on the differential, native coverage and matching
checksums, not on a ratio.

Recursive aggregate storage belongs to one native state at a time: a
continuation suspended by a scheduler yield stays resident in its state, arena included,
until it resumes; a native spawn does not suspend its parent; and every other native
entry starts a fresh arena. Before a resident continuation resumes compiled code, it
synchronizes appended fields and clears its arena if no exported aggregate shares it and
no owned or borrowed tree remains in its current, outer, staged or pending-result windows.
The clear keeps the field buffer's capacity; a live tree prevents reclamation. These
ownership checks and reuse are `tested` by the host-built continuation tests and the
VM/native agreement fixtures in the [native cost record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md#resident-arena-reclamation-2026-10-07).
The compiled program reuses one ownership-released
high-water field buffer, and a native closure task that finishes in its first chunk hands
its state to the body's next task when the state holds nothing that can outlive the task:
no call, no object, no started task, and a tree arena no aggregate shares and that holds
no buffer. This representation reuse is outside guest heap accounting and is governed by
ADR-0107.
[The benchmark record](../../benchmarks/memory/RESULTS.md) holds every later run,
including the slowest rows, and the rerun requirements.

## Cost model

What an operation means is fixed by value semantics; what it costs is the engine's
business, and the two are stated separately. The semantic column is `specified` here for
every engine: the complexity a program may plan around. The optimization column is what
the current engine `implemented`, which may improve without any program changing meaning.
Costs are for the VM and the native tier; the tree walker is a test-only reference
and makes no cost claim.

| Operation | Semantic complexity | Current optimization |
| --- | --- | --- |
| Assignment `let b = a` | O(1): a value is copied, and later writes to either are invisible to the other | The count is shared; the last use of `a` transfers it with no count operation |
| Passing an argument | O(1) by value; `inout` threads the place in and out | Read-only arguments are borrowed; eligible local field, index and key paths move out and back, uniquifying each shared hop. Cells, borrowed roots, slices and cleanup-observed places retain conservative seating. A function's plain `<T>` is copyable, so its body shares a `List<T>` argument and never scans it for resources on exit; only a `<resource T>` body that takes a container by value walks it at exit, and its signature says so ([ADR-0179](../decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md)). A `read` parameter avoids the walk |
| A channel send | O(1) for the handoff; the receiver gets its own value | A unique last use moves; otherwise both sides share the storage until one writes, which copies the written path |
| A crossing of a resource (`Transfer`) | O(1) move; the sender's binding is gone | The same move; no count changes |
| Slicing `xs[a..b]` | O(1): a slice is a new list value | A window over the shared storage; a write detaches the visible window. A list whose elements may be linear cannot be sliced (`linear-slice`), so taking a slice never copies |
| `Bytes` | O(1) slicing and indexing; a write is O(1) on storage nothing else shares and O(window) otherwise; endian reads and writes are O(width) | One contiguous buffer with an offset and length; a write to a shared buffer copies only the written window |
| Strings | Immutable values; building one with `{}` is O(length) | A literal is one immortal node per process; a one-character string is stored inline |
| UTF-8 conversion | `encode_utf8` and `decode_utf8` are O(length) | Each copies the bytes once; decoding validates them first |
| Hashing a key | O(size of the key) | A structural walk of the key, done again at each lookup |
| Map and set operations | Expected O(1) lookup, insert and remove; iteration in insertion order | A hash index from key to position over an insertion-ordered entry list |
| `spawn` | O(1) to create a task; captures are copied, linear ones moved | Captures share storage with the parent copy-on-write; a task record is reused after retirement |
| Suspension (`join`, `send`, `receive`, fuel) | O(1) to park and resume | A context switch swaps frame and register vectors |
| Cleanup | Every resource closes exactly once, in reverse order | Large drops go to a per-task deferred queue drained at 256 values per turn |
| Release of a copyable value | Lexical where it can be observed: a value that may reach a channel is released when its block ends, in the cleanup order of resources; any other value whenever the engine likes | Last use, move and reuse for every binding whose type cannot reach a channel. A function-typed or generic local is never moved or borrowed: its last use is a copy and a release, one count increment, one decrement and one instruction more than a move, and in-place reuse holds after the release; each release of it and each store into it tests one flag of its body, and a block end whose only owners are shadows is one instruction. A by-value parameter whose type may reach a channel is never moved, so a write to a local copied from it copies the written storage once, and its argument is never lent: the caller copies it, one count increment and decrement. An evaluated temporary that may reach a channel is named by the unwind plans until its last use and is never turned into a borrow meanwhile, the same count pair; no instruction is added. While a channel is live, the release asks the cached two-bit answer and walks the value the first time; a value that reaches a channel is kept to its block's end and drained whole outside the per-turn budget; and a release that leaves more than 1024 values to drain walks the rest once, outside that budget, to find the ones that reach a channel, with a fixed number of allocations, none per value |
| Fallback | None: the native tier gives the VM's answer | A body or region the native tier does not compile runs on the VM; a guard that fails falls back at that loop |

Three tools expose the optimization column. `wzi explain-memory` reads the compiled code
and names each place that is threaded rather than copied, each path write and the hops
it uniquifies, and how each channel send and each spawned task's capture crosses: moves
because its type forbids a copy, moves unless something else shares it, or is copied.
It also names every list or `Bytes` slice as a window that keeps its source's storage
alive. `wzi run --observations` reports a `crossed` event for every committed send, spawned
capture and task result, with its site and whether it moved or was copied, beside the
scheduling and host events of [tooling.md](tooling.md#runtime-observations). It reports
a `copyOnWrite` event for every copy of shared storage, with the copying instruction's
site and the elements the new storage received, and the summary counts them per source
line, so a copy repeated in a loop shows as a count at that line. A copy is a write that
found its storage shared, or a read: the VM reading a native-tier list or map that another
value still shares converts it to the VM's representation, which copies every element.
Inside native code the site is the native chunk's exit instead; the tree walker does not
report them. The runtime counters behind `wizc::memory::runtime_counters` count
allocations, frees, count operations, copy-on-write clones, reuse, deferred drops,
`Bytes` slices with the bytes they retain and the bytes separating writes copy, and crossings by move, by copy and by
promotion; promotion stays zero because only `Shared<T>` and actor state promote
and neither has shipped. The `large-send` warning names a send of a bound collection or
`Bytes` the sender reads again, which may copy. These are `implemented` and `tested`; costs measured
by the [benchmark comparison](#benchmark-comparison) are its
retained runs, not guarantees.

## Benchmark comparison

This is the comparison as designed: compare against Go, Nim (ARC and ORC), and Swift, and report
each result on a named machine; no ratio is a pass mark
([ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md)). Seven
committed workloads run today, against Go only. They run items 1 and 2, part of item 3 (100k
tasks with no promotion, so no 1M run and no crossover against atomic promotion) and a smaller
item 6 (a one-million-node drop, not ten million), with same-frame reuse and mixed list/map
churn ([benchmark README](../../benchmarks/memory/README.md)). Nim, Swift, items 4, 5 and 7 and
the rest of items 3 and 6 remain separate work, and item 4 and item 7 cannot run until
`Shared<T>` and a Wasm build exist.

1. **Alloc churn** (binary-trees + list/map workloads): how does naive RC + reuse compare
   with Go's bump allocator?
2. **COW mutation loop**: repeated `xs[i] = v` on unique vs shared lists, which validates
   refcount-uniqueness makes value semantics cheap.
3. **Green-task fan-out**: 100k to 1M green tasks passing messages, deep-copy vs
   atomic-promotion, to find the crossover point.
4. **Shared atomic stress**: N threads hammering one `Shared<T>`, to quantify worst-case
   contention accepted.
5. **Acyclicity audit**: every reference-bearing route, including closure and opaque
   payloads, either proves no back-edge or is rejected.
6. **Deep-drop pause**: free a 10M-node structure; calibrate the eager/deferred threshold
   and per-scheduler-tick drain budget, and measure maximum pause and total cleanup latency.
7. **Wasm smoke test**: the RC runtime compiled to linear memory, early.

The ordered 12-step implementation checklist for the VM engine (allocator → RC ops →
iterative drop → Perceus insertion → drop-guided reuse → COW/uniquify-chain → scheduler
contract → channels → deferred frees → borrow inference → `Shared` acyclicity →
Wasm build) lives in [research/memory.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/memory.md) §D.

## Revisit if

Revisit the selected memory model only under ADR-0086's condition as ADR-0176 restates it: the
owner reads a comparison under general native lowering as too costly after profiles show
dispatch and representation overhead are no
longer dominant, and allocation or reclamation is measured as the dominant cost.
Recorded as a superseding ADR only with those numbers in hand.
