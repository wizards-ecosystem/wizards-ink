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
The types are prelude types written in Wizzy (G-096); the compiler written in Wizzy keeps the typed
ids of [ADR-0207](../decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md).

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

**Persistence.** `snapshot()` turns a domain into plain records, its tag and every slot with its
generation and, when live, its payload, which `std.json` encodes as any derived struct; `restore()`
rejects a malformed snapshot with a path, such as a vacant slot at generation 1, and does not verify
handles, because every access checks them. A handle has no plain form yet. A program that merges a loaded domain into a live one remaps its
handles through a `Map<Handle<T>, Handle<T>>`.

| Operation | Semantic complexity | Note |
| --- | --- | --- |
| `insert` | Amortized O(1) when it appends, O(log s) when it reuses a vacant slot, s the slot count | A tree of vacancy counts over the slots finds the lowest vacant slot; it doubles as the slots grow. Every list moves out of the domain for the call, so nothing is copied while the domain's storage is unshared |
| `remove` | O(log s) | Plus one copy of each list it writes when the domain's storage is shared |
| `get`, `contains`, `a[h]` | O(1) | `a[h]` runs one stale-handle check, then reaches the slot as a path. A write through `a[h]` on shared storage copies the slot table once, one count per payload |
| Copying a domain | O(1) | Storage is shared until the first write |
| `add_node` | Amortized O(1), or `insert`'s O(log s) on reuse | Appends two empty adjacency lists for a new slot |
| `connect` | `insert` plus O(degree) of the endpoints | Adjacency is kept in ascending link-slot order, so a link in a new highest slot is placed in O(1) |
| `disconnect`, `remove_node` | O(degree) per link removed, plus `remove` | |
| `outgoing`, `incoming`, `source`, `target` | O(degree) for a node's links, O(1) for a link's ends | `outgoing` and `incoming` build a new list of links |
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

## Value layout

Both engines use one layout for every value, so no value is copied to cross between them
([ADR-0216](../decisions/0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md)).
The [implementation checkpoint](#implementation-checkpoint) says where today's engine differs.

**A `Value` is 32 bytes with a fixed layout.** A one-byte kind sits at offset 0 and the payload at
offset 8: an integer, float or boolean inline, a pointer to a counted node or block, or a three-word
window (`List` and `Bytes`: storage, start, length; a wide integer: its width and two words).
Compiled code reads a field or element at those offsets with no helper.

**Every counted object starts with one count word.** The word holds the reference count, the bit
that marks atomic promotion, the two bits of
[ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)'s cached "reaches a channel"
answer, and the immortal sentinel. Retain adds one; release subtracts one, and the release that
takes it to zero drains the object. Uniqueness, which copy-on-write and in-place reuse ask, is the
count being one.

**A struct value, an enum value and a tuple are one block.** The block is the count word, the
struct or enum identity (4 bytes), the variant (4 bytes), the field count (4 bytes) and 4 spare
bytes, 24 bytes in all, followed by the fields as `Value`s.

| Value | Block |
| --- | --- |
| `Point(x: 0.0, y: 0.0)` | 24 + 2 × 32 = 88 bytes, one allocation |
| `Shape.Rect(3.0, 4.0)`, `Shape.Circle(2.0)`, `Shape.Empty` | 88 and 56 bytes, and no allocation: each variant is its own size |
| `Some(node)`, `None` | 56 bytes, which points at `node`'s own block, and no allocation |
| `(1, "a")` | 88 bytes |

A variant with no fields is one immortal block per process, like a literal string: every `None`
shares it, and no count operation touches it. Whether the block is a struct, an enum value or a
tuple is the kind of the `Value` that points at it, so destructuring a struct into a tuple keeps
its block. A resource is a struct and is a block;
its `close` runs from its cleanup plan, not from the drain.

**A list of scalars is flat.** A list's storage is one counted buffer of `Value`s, or of one scalar
kind at its own width:

| Width | Element types |
| --- | --- |
| 1 byte | `Bool`, `I8`, `U8` |
| 2 bytes | `I16`, `U16` |
| 4 bytes | `I32`, `U32`, `F32` |
| 8 bytes | `Int`, `Float`, `U64`, `F64` |
| 16 bytes | `I128`, `U128` |

A list takes the flat form of the first element it receives, so `[]` has no element form until
its first push and `[1, 2, 3]` is flat from the start. Writing an element of another kind turns
the list general; typing makes that impossible for a list of scalars. Any other element type,
including `Unit`, a struct of scalars and text, is general: one 32-byte `Value` per element. A
slice is a window over either storage.

**Drain and reuse.** A block's drain pushes its fields onto the release worklist in field order,
as a node's buffer did, so cleanup order is unchanged. A flat buffer has nothing to drain. A
released block is reused by its own frame only for a block of the same field count; a released
list buffer, map or other node only for one of its own type.

**Copy-on-write and in-place reuse.** A write through a shared block copies its fields into a new
block, retaining each, and counts one copy-on-write clone of that many elements; a write through a
unique one is in place. A list write follows the window rules of the
[implementation checkpoint](#implementation-checkpoint) on either storage, and a flat copy copies
words.

**What keeps its node.** Text keeps one counted node over its bytes, with a one-character string
inline in the `Value` and literals immortal. Maps, sets, deques and heaps keep a counted node over
their table or buffer. Closures, tasks, channels, faults and secrets keep their counted nodes.
`Bytes` keeps its window over one byte buffer.

**What stays out.** No payload of variable size is stored inline in its parent: copying such a
value would cost its size, against the O(1) assignment and slicing the [cost model](#cost-model)
specifies. Fields stored at their scalar width, niche-filled options and flat lists of structs
need a value's concrete type, which the erased VM does not have; they wait for monomorphized code
(G-109). No value leaves reference counting for a compiler-assigned region: the E-7 experiment found
one program in 74 that gained ([ADR-0216](../decisions/0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md)).

**Native code uses the same storage.** A native register holds a pointer to the block itself, and
a native integer list reads and appends through a pointer to the list's own buffer. Native code
retains and releases at the WIR-M operations the VM executes, inline, and hands a last release to
the runtime, which drains the block as the VM does; it allocates through the same frame pools, so
counting a native run records events without changing what runs. Two laws hold of every run on
both engines: its allocations equal its logical frees, and the native tier's allocations, frees,
copy-on-write clones, crossings and releases beyond retains equal the VM's. Retain and release
pairs are not compared one by one, because an engine that lends a value where the other copies it
adds or removes a pair no program can observe. `cargo test -p wizc --test
corpus` checks both for every run program.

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

Native code reads and writes the shared layout of the [value layout](#value-layout) section in
place: a struct or enum value is a pointer to its block, and a list of `Int`s is read and appended
to through a pointer to its flat buffer, so neither engine copies a value to hand it to the other.
Direct JIT append windows are restricted to uniquely owned buffers; release builds validate the
published length and capacity and the suspended register window before rebuilding a Rust length
([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).
Compact native task records use last-handle retirement and a reusable slot arena; an
escaping materialized task owns its result through the ordinary guest heap, and a completed
join consumes the native handle. Sequential spawn/join therefore retains storage
proportional to peak live tasks, not total spawns. Direct calls keep their register
windows in one buffer per compiled program, 256 levels deep, allocated at the program's
first entry into compiled code; a call chain that leaves
compiled code copies its windows into state-local vectors that are reused in proportion to
peak suspended depth, and a suspended call consumes the same argument window as a
synchronous call when it completes. A standalone frame with counted registers uses the
same reuse pool as a VM frame if its body makes no direct machine calls. The pool follows
the suspended frame and releases its remaining blocks when that frame returns or unwinds.
Bodies that can enter direct machine calls use the allocator for their guest blocks.
Native map cardinality estimates
can accelerate growth only within the next geometric capacity step; they never authorize a
one-shot allocation proportional to an arbitrary key bound. The native integer map still keeps
its own entry table beside the guest map and copies it back when the VM reads the map.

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

A native closure task that finishes in its first chunk hands its state to the body's next task
when the state holds nothing that can outlive the task: no call, no object, no block and no
started task. This representation reuse is outside guest heap accounting and is governed by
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
| Building a struct, enum value or tuple | O(fields) | One block from the frame's pool; a variant with no fields is the process's one immortal block, with no allocation ([value layout](#value-layout)) |
| Reading or writing a list element | O(1) | A list of one scalar type stores its elements flat at their width; any other list stores 32-byte values. A write to shared storage copies the visible window first |
| Passing an argument | O(1) by value; `inout` threads the place in and out | Read-only arguments are borrowed; `inout` field, index and key paths move out and back, uniquifying each shared hop, including a path into a linear owner, whose cleanup plans name the moved path, and a path through a captured variable or a closure's cell. A place keeps conservative seating, sharing its value with the call so that a write in the callee copies it, when its root is borrowed for the call, when it is a slice, when a resource holds it, and when its value may reach a channel and its owner is held to its block's end. A function's plain `<T>` is copyable, so its body shares a `List<T>` argument and never scans it for resources on exit; only a `<resource T>` body that takes a container by value walks it at exit, and its signature says so ([ADR-0179](../decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md)). A `read` parameter avoids the walk |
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
| Attenuating a capability | O(1) for the narrower value, plus the names `env.only` keeps; the capability it came from is unchanged, and an operation through it checks its rights and each `revocable` it descends from | `fs.read_only` and `fs.read_write` open a host directory handle beneath the parent's, one host call; `revocable` copies its chain of revoker ids and adds one; `delegate` wraps the value in one block. A directory or network operation tests the rights bits and looks each id of its chain up in the revoked set |
| A native C-ABI call | O(size of the arguments) beside the C function's own time: scalars and handles cross as words, and a `Bytes` view or `String` is copied for the call ([spec 15](../spec/15-foreign-boundaries.md)) | Each view is copied into a region and an `inout` region comes back as new `Bytes`; a `String` becomes a NUL-terminated copy. The call runs on the one host thread with no scheduler turn, so no other task runs until it returns, and a callback enters the VM through the dirty entry |
| A component call | O(size of the arguments and result): canonical values are copied in and out, and a resource crosses as its handle | The component compiles once per artifact; each call runs the guest on a fresh OS thread with a fresh fuel budget of 2^30 and serves its imports over a channel; a `Bytes` crosses as a Wasm list of one value per byte |
| `supervise` | O(1) beside the body's own cost: the body is the one task of a scope of its own, its captures follow `spawn`, and a restart runs it again as a fresh task | One scope and one task record, as `scope` and `spawn` take; a restart policy keeps the body's closure, whose `Copy` captures it shares; a contained failure renders and redacts its report once into the `Fault` |
| Fallback | None: the native tier gives the VM's answer | A body or region the native tier does not compile runs on the VM; a guard that fails falls back at that loop |

Three tools expose the optimization column. `wzi explain-memory` reads the compiled code
and names each place that is threaded rather than copied, each `inout` place that shares its
value with the call instead, each path write and the hops it uniquifies, and how each channel send and each spawned task's capture crosses: moves
because its type forbids a copy, moves unless something else shares it, or is copied.
It also names every list or `Bytes` slice as a window that keeps its source's storage
alive. The report gives the layout of each declared struct and enum variant, including unused
ones. Scalar list literals report their packed element width, including the width an empty list
will use when populated. The JSON object has separate `functions` and `declarations`
arrays. Each function lists its decisions. Each declaration gives its name in `declaration`,
the `layout` and the source location in `at`. `wzi run --observations` reports a `crossed` event
for every committed send, spawned capture and task result, with its site and whether it moved or was copied, beside the
scheduling and host events of [tooling.md](tooling.md#runtime-observations). It reports
a `copyOnWrite` event for every copy of shared storage, with the copying instruction's
site and the elements the new storage received, and the summary counts them per source
line, so a copy repeated in a loop shows as a count at that line. A copy is a write that
found its storage shared, or a read: the VM reading a native-tier integer map that another
value still shares converts it to the VM's representation, which copies every entry; a list
or block needs no conversion, because both engines share its layout.
Inside native code the site is the native chunk's exit instead; the tree walker does not
report them. The runtime counters behind `wizc::memory::runtime_counters` count
allocations, frees, count operations, copy-on-write clones, reuse, deferred drops,
`Bytes` slices with the bytes they retain and the bytes separating writes copy, and crossings by move, by copy and by
promotion; promotion stays zero because only `Shared<T>` and actor state promote
and neither has shipped. They also count the bytecode instructions the VM dispatched, in total and
by kind (constants, moves, paths, releases, arithmetic, compares, branches, calls, builtin calls,
returns, cleanups, builds, variant tests, iteration, tasks); native code dispatches none. The `large-send` warning names a send of a bound collection or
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
