# ADR-0146: A literal string is rooted for the life of the process

- Status: accepted
- Date: 2026-09-13
- Extends: [ADR-0018](0018-research-pass-refinements.md), **Memory**, the sentence
  "**Immortal counts** for interned strings/metadata/constants": this record says who owns
  an immortal node, how long it lives, and which threads may read it
- Extends: [ADR-0010](0010-memory-optimized-rc.md), **Decision**, "Non-atomic counts by
  default (thread-confined values)": an immortal node has no count writes, so it is the one
  heap node that host threads may share without an atomic count
- Extends: [ADR-0140](0140-teardown-retires-through-bounded-synthetic-turns.md),
  **Decision**, "Teardown must fully clean up. It may not truncate, leak, or skip.": a rooted
  literal node is owned by the process root, not by any machine, so machine teardown has
  nothing of it to retire
- Reaffirms: FD-07 in the [fault-domain table](../design/interactions.md) that
  [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) governs (a
  failed allocation ends at the allocation boundary);
  [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)'s closed portable
  runtime, whose strings stay image indices
- Supersedes: none

## Problem

A string literal the VM loads is an immortal heap node. `Value::interned_str` in
`crates/wizc/src/interp/value.rs` keeps a `thread_local!` map from text to `Heap<String>`.
The first load of a text allocates the node with `Heap::new_immortal_with`, which sets the
count word to the `IMMORTAL` sentinel (`usize::MAX`) in `crates/wizc/src/interp/heap.rs`.
Every later load clones the handle. `Clone` and `release` test for the sentinel first, so a
literal generates no retain or release. `docs/design/memory.md` states it: "Literal strings
use immortal nodes, while dynamic strings remain counted." The test
`interned_strings_use_the_immortal_count_without_rc_traffic` pins it. Single-character
literals are stored inline and never reach the map.

Nothing ever frees these nodes. Rust drops the thread-local map when the thread exits, and
dropping an immortal handle is a no-op, so each node and its text buffer stay allocated
with nothing pointing at them. The scheduled CI `miri` job in `.github/workflows/ci.yml`
runs `cargo miri test -p wizc --lib --locked interp::` with no `MIRIFLAGS`, and Miri's leak
check fails it at base `0f3049a` on exactly those two allocations. The
[batch-6 gate record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/batch-6-integration-gate-2026-09-01.md) shows the
earlier local run passed only with `-Zmiri-ignore-leaks`. The owner has refused that flag and
refused skipping the affected tests. Either one switches off leak detection for all
interpreter code under the tool that
[G-026](../../ROADMAP.md) relies on for the unsafe runtime TCB.

The obvious repair is to free the nodes when the thread's interner is destroyed. The
runtime-tcb lane's second contract asked for exactly that, and the lane stopped because the
repair is unsound. `wizc::vm` is a public module. It re-exports `Vm`, and `Vm::new*` and
`pub fn call_named_fn(&mut self, id: FnId) -> Trap<Value>` are public. `Op::Str` produces
`Value::interned_str`. `wizc::interp::value::Value` is a public `'static` enum. Safe code in
another crate, of the kind [`crates/wizc/tests/call_depth_defaults.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/call_depth_defaults.rs) already writes, can
therefore keep a literal `Value`, or a `Vm` over a leaked `Program`, in a `thread_local!`
of its own. Rust leaves the destruction order of thread-locals unspecified, and its
documentation makes destructors best effort: they do not run for the main thread under
pthread TLS, and at process exit on Windows they may run only on the exiting thread. If the
interner is freed first, that foreign destructor's `Heap::drop` reads the count word of a
freed node. Inside `wizc` alone the free would be sound: moving the interner into `Engine`'s
single destructor fixes the order. The public surface is what breaks it.

The fix must also respect [G-024](../../ROADMAP.md)'s rule that long-lived state stays
bounded. A per-thread design that never frees grows with the number of threads that ever
ran a machine. A survey at `0f3049a` finds that no production code in `crates/wizc/src` or
`crates/wzi/src` runs the interpreter on per-request threads today. Every checker thread
spawn is inside a test module. The one non-test thread in `wzi` is the language server's
frame reader, which runs no guest code. `serve`, the language server and both MCP eras never
construct a `Vm`. `wzi run`, `wzi test` and `wzi repl` execute on the main thread, and the
REPL builds a new `Vm` over a freshly compiled `Program` for each entry, carrying bindings
between machines in `MainState`. The bound therefore protects future hosts rather than
repairing a present leak, but it decides between designs that look equally sound.

## Program

[`examples/v0.1/fizzbuzz.wzi`](../../examples/v0.1/fizzbuzz.wzi) loads `"FizzBuzz"`,
`"Fizz"` and `"Buzz"` a hundred times from `fizzbuzz`, which `main` calls in a loop. Run on
the VM, each text becomes one immortal node the first time it is loaded, and every later
load copies a handle and writes no count. Under this record the program's output, its
counters for retains and releases, and its allocation profile on one thread are unchanged.
The difference shows only at the edges the Problem names:

1. A host test thread runs the program and exits. Miri finds every literal node reachable
   and reports no leak.
2. A host keeps a literal returned by `Vm::call_named_fn` in its own `thread_local!`, whose
   destructor reads the text. The read is valid whichever destructor runs first.
3. Sixty-four host threads run the program one after another. They share the same three
   nodes, and the process holds three literal nodes, not one hundred and ninety-two.

## Decision

**Every immortal node is published into one process-wide root and is never freed.** A
single `static` literal root owns, for each distinct literal text the process has loaded,
exactly one immortal node carrying the `IMMORTAL` sentinel. It is the only constructor of
immortal nodes. A node is rooted before any handle to it exists, so every immortal node is
reachable from a `static` for the rest of the process. That reachability is what Miri's
leak check requires, with no flag. Every thread's handles to that text point at the same
node, and no node is ever dropped or deallocated, so no destructor order, thread exit or
foreign `thread_local!` can observe a freed node. Each `Vm` resolves a program string index
to its rooted node the first time it loads that index and keeps the handle in a per-machine
literal slot. Every later `Op::Str` for that index copies the slot's handle, touching
neither the root's lock nor any count. The thread-local `STRINGS` map is removed. The public
Rust API, every Wizzy program's meaning and output, and the portable artifact are unchanged.

### Ownership and lifetime

The root is the owner. A machine, a thread, a `Program` and a `Value` hold borrowed
handles, and dropping any of them is the no-op that dropping an immortal handle already is.
The root's contents grow only when a text is loaded for the first time in the process, and
shrink never. Memory the root holds is bounded by the distinct literal texts of every
program the process has executed, plus one node and one table entry per text. Literal
texts come from compiled source, so a running program cannot mint new ones.

Before this record, ADR-0018's immortal count was a counting rule without a lifetime. From
this record, "immortal" means exactly "owned by the process root". An unrooted immortal node
cannot be constructed. `Heap::new_immortal_with` stops being a free-standing constructor and
becomes the root's private publication step. A later immortal kind that ADR-0018 names, such
as aggregate constants or type metadata, enters the same root under its own record. It
never gets a second immortal mechanism.

### Sharing across host threads

`Heap<T>` handles stay `!Send`, because they are thread-confined by `PhantomData<Rc<()>>`.
Only the root's entries cross threads: a raw node pointer inside a wrapper that carries
`unsafe impl Send` and `unsafe impl Sync`. A thread builds its own handle from that pointer
without writing to the node. The invariant named at those `unsafe impl`s is: **after
publication, no code writes an immortal node's header or payload.** The heap already enforces
it on every path that writes:

- `Clone` and `release` return before the count write when the word is `IMMORTAL`.
- `is_unique` is false for the sentinel. `make_mut` therefore detaches into a new counted
  node, and `try_unwrap` returns the handle.
- `drain_into` and `Drop` stop at `release`.
- Frame pools receive only retired blocks, and an immortal node is never retired.

Concurrent reads of an unwritten node are not a data race. The `String` payload is `Sync`.
This extends ADR-0010's non-atomic default without contradicting it: a count that is never
written needs no atomicity. ADR-0018's per-green-thread confinement of counted values is
unchanged, and the production scheduler still runs one OS thread.

### The lock covers the table, not the work

The root is a `static` table behind one mutex, and a load follows these steps:

1. Lock, look up the text, and unlock. A hit returns the rooted pointer.
2. On a miss, allocate and construct the candidate node outside the lock, through the heap's
   one allocation boundary. A failed allocation ends at `handle_alloc_error` before anything
   is rooted, as FD-07 states.
3. Lock and reserve the entry's capacity fallibly. A reservation failure is reported as the
   same allocation failure. Then insert the candidate if the text is still absent, and
   unlock.
4. If another thread rooted the text between steps 1 and 3, free the unpublished candidate
   through the existing unpublished-node guard and use the rooted node.

No guest code, callback, allocation of a node, I/O or cancellation poll runs under the lock.
The only code under the lock is a lookup, a fallible reservation and a move, none of which
can panic, so the lock cannot become poisoned. Acquiring it treats a poisoned lock as the
bug it would be.

### Counters

`RuntimeCounters` keeps its fields. `immortal_allocations` counts nodes the calling thread
published into the root. `immortal_hits` counts literal loads served by a node that already
existed, whether the load came from the root or from a machine's literal slot. A losing
candidate in step 4 is counted in neither. `retains`, `releases`, `live` and the pool counters
never move because of a literal handle. On one thread these meanings match today's. On a
second host thread, loading a text the first thread already rooted records a hit where it
used to record an allocation.

### What `docs/design/memory.md` says afterward

The immortal-counts bullet under the design section becomes:

> **Immortal counts** (Python 3.13's trick): interned strings, type metadata, and
> compile-time constants carry a sentinel count, so RC ops are no-ops. An immortal node is
> owned by one process-wide root and is never freed
> ([ADR-0146](../decisions/0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)),
> so it is freely shareable across green threads and host threads with no promotion or
> copying.

In the implementation checkpoint, "Literal strings use immortal nodes, while dynamic
strings remain counted." becomes:

> A literal string is an immortal node published once per process into the literal root,
> which owns it until the process exits. Every machine on every host thread that loads the
> same text shares that node, and a machine keeps the handle in a literal slot, so a repeated
> load neither consults the root nor writes a count. The root grows with the distinct
> literal texts the process has executed and never shrinks. Dynamic strings remain counted.

The rest of the checkpoint is unchanged, including "Runtime counters cover every
allocation/free, retain/release, COW clone, reuse, immortal hit, and deferred-queue level".

## Rejected

- **A per-machine constant pool.** Literals would be owned by the `Vm`, `Program` or session
  that loads them and freed with it, with zero traffic inside the machine and a copy into a
  counted node wherever a value leaves. Values leave through more exits than the public
  API. `call_named_fn` returns a `'static` `Value`. The REPL carries `MainState` from one
  machine into the next over a newly compiled `Program`. The engine's orphaned deferred queue
  is shared by every machine on the thread, and it outlives a departing machine while
  another still runs (`a_departing_machine_leaves_orphans_to_whoever_is_still_running` in
  `heap.rs`). Each exit would need a walk of the escaping value, costing its size, and the
  list of exits would be a soundness obligation no type checks: one missed exit is a
  use-after-free. The sound form of this option gives `Value` a lifetime tied to its
  machine, which changes every public signature that mentions `Value` and every frontend
  and integration test that holds one. Lua can own interned strings per state
  (`G(L)->strt`, freed by `close_state`) because a C host sees values only through the
  state's stack. A Rust host of `wizc` holds `Value` directly.
- **Per-thread nodes registered in a process-global root.** This is the minimal form of the
  chosen mechanism: keep the thread-local map and root each node in a `static`. It is sound,
  and Miri passes. But each host thread that ever runs a machine leaves its own copy of every
  literal behind, so retained memory has a positive slope in thread count for any
  thread-per-request host, which is the shape G-024 forbids. Sharing one node per text
  removes the slope, at the cost of the cross-thread read invariant above.
- **Counted interned handles.** Nodes would carry a per-thread live count and be freed once
  the interner is gone and the count reaches zero. This is sound in any destructor order, but
  every copy and drop of a literal would write a counter, which is the retain and release
  traffic ADR-0018's immortal count exists to remove. It breaks the pinned zero-traffic test.
  It also makes the last drop depend on reaching thread-local state that may already be
  destroyed.
- **Sealing the public exits.** `vm` and `interp` would become crate-private behind the query
  and `api` surface, and the interner would move into `Engine`'s destructor. `wzi` calls
  `wizc::vm::run_main_with_profile`, `wizc::interp::run_main_with_profile` and
  `wizc::interp::eval::fresh_seed`, and more than twenty integration tests under
  `crates/wizc/tests` construct `Vm` or match `Value`. Soundness would rest on a visibility
  boundary that one later `pub use` silently reopens. Memory would still be freed only at
  thread exit, so a long-lived thread grows exactly as it does under the chosen design, and
  best-effort thread-local destructors mean the free may never run where it matters. Whether
  frontends should reach the VM only through queries is a separate decision about the API,
  not a side effect of literal ownership.
- **Literals as borrowed data in the image or the `Program` constant table.** `Program` is
  not `'static`, so a literal borrowed from it cannot live in a `'static` `Value`. Borrowing
  from process-lifetime storage needs the same root this record chooses. On top of that it
  adds a third string representation beside `Inline` and `Heap` that every string operation
  must match, widens the string handle from one pointer to a two-word slice, and cannot
  represent the aggregate constants and metadata ADR-0018 names, which need the node form.
  The portable runtime already keeps strings as `u32` indices into its verified image, and
  that works because ADR-0114's closed contract never lets a value outlive the image borrow.
  The VM's values do outlive theirs.
- **Free the interner at thread exit inside `value.rs` and `heap.rs`.** This was the
  withdrawn runtime-tcb second contract. It is unsound for the reason the Problem gives.
- **`-Zmiri-ignore-leaks` or skipping the affected tests.** Refused by the owner. Either one
  removes leak detection from all interpreter code under G-026's tool.

## Interactions

- **Memory:** extends ADR-0018's immortal count with an owner and a lifetime, extends
  ADR-0010's confinement default to cover unwritten shared nodes, and scopes ADR-0140's "may
  not leak" to what a machine owns. Counted values, reuse, COW, iterative drop and the
  deferred queues are unchanged. The tree-walking reference interpreter builds literal text
  as counted strings and is unchanged.
- **Effects:** none.
- **Authority:** none.
- **Concurrency:** green-thread sends of literal values already share without copying, and
  still do. Host threads running separate machines now share literal nodes read-only under
  the invariant above. The production scheduler stays single-threaded.
- **Tooling:** no protocol, diagnostic or CLI output changes. `wizc::memory::runtime_counters`
  keeps its fields, with the per-thread meanings stated under Counters. The retained memory
  gate records zero immortal allocations and hits in every workload, so its counters are
  unaffected.
- **Native and component boundaries:** the native tier rejects bodies containing `Op::Str`
  (`rejects_a_body_with_heap_operations` in `native.rs`), so native lowering does not change.
  The portable image and `wizrt` keep strings as image indices. No foreign boundary sees a
  node.
- **Self-hosting:** the root is runtime substrate, which
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) keeps in Rust. None.
- **Lanes ([ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md)):** the change touches
  `crates/wizc/src/interp/heap.rs`, `crates/wizc/src/interp/value.rs`,
  `crates/wizc/src/vm/exec.rs` (one field and the `Op::Str` arm) and
  `docs/design/memory.md`. The runtime-tcb candidate `4d51a19` adds a `Site::Immortal`
  fault scenario and a test-only `reclaim_immortal` that deallocates an immortal node by
  hand. Under this record, that scenario must publish through the root with a text unique to
  the test, assert that the node stays rooted and undropped, and delete `reclaim_immortal`,
  because freeing a rooted node leaves a dangling root. The explicit-moves draft also
  changes `vm/exec.rs`, so the two changes are sequenced rather than run in parallel on that
  path.
- **Compatibility:** this lands during greenfield incubation. ADR-0126 excludes allocator
  internals from source-compatibility promises. No migration epoch or targeted diagnostic is
  created.

## Migration status

No stability stage is involved. Programs, syntax, types, output, the portable artifact and
the public Rust API are unchanged, so a pinned project observes nothing. The implementation
order:

1. Add the literal root and its publication step in `heap.rs`, with the invariant named at
   the `unsafe impl`s and at each read of a rooted node.
2. Make `Heap::new_immortal_with` private to that step.
3. Replace the thread-local map in `Value::interned_str` with the root.
4. Add the per-machine literal slots to `Vm` and route `Op::Str` through them.
5. Rewrite the runtime-tcb immortal fault scenario as the Lanes interaction states.
6. Update `docs/design/memory.md` in the two passages quoted above, add the record to the
   decision index, and add it to row F02 of the
   [foundation law matrix](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/foundation-law-matrix.md) as extending ADR-0018,
   ADR-0010 and ADR-0140.

The CI `miri` job is unchanged.

> **Scope note, 2026-09-26.** The CI `miri` job has since changed: by the owner's decision of
> 2026-09-22 it runs the scoped set that [`scripts/miri_scope.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/miri_scope.py) names, which keeps this
> record's literal tests, instead of every `interp::` test, for the reasons in the
> [runtime TCB record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime-tcb-sanitizers-2026-09-22.md). This note changes
> nothing this record decides.

> **Scope note, 2026-12-22.** The Miri job runs one test today,
> `a_refused_copy_preserves_owners_and_closes_nested_resources_newest_first` of
> `crates/wizgen/tests/object.rs`, under both borrow models
> ([`scripts/verify.py`](../../scripts/verify.py)). None of this record's tests is among
> them, and `scripts/miri_scope.py` is gone. This note changes nothing this record
> decides.

## Acceptance

- `cargo miri test -p wizc --lib --locked interp:: -- --skip every_recursive_heap_payload_drops_iteratively_on_a_small_stack`
  passes on Linux with no `MIRIFLAGS`, exactly as the CI `miri` job runs it, within that
  job's 360-minute default limit.
- **Thread exit, any destructor order:** a unit test under `interp::` spawns a thread that
  loads a literal and stores it in a `thread_local!` declared by the test, whose destructor
  reads the text. It runs in both orders, with the test's thread-local initialized before
  and after the thread's first load. The thread exits, the destructor reads the full text,
  and Miri runs the test.
- **Public path unchanged:** an integration test in `crates/wizc/tests` obtains a literal
  `Value` from `Vm::call_named_fn`, keeps it in its own `thread_local!`, reads it from that
  thread-local's destructor, and exits the thread.
- **Cross-thread sharing:** a unit test under `interp::` has two threads load the same text
  concurrently. Their handles point at one node (`ptr_eq`), both read the text, the summed
  `immortal_allocations` is 1, and Miri's data-race detector reports nothing.
- **Abnormal exits:**
  - A thread that panics while holding literal values joins with an error. The node stays
    rooted, and a later load of the same text records a hit and no allocation.
  - A VM run that is cancelled, and one that panics, while literal values are live finish
    with `retains` and `releases` unchanged by literal handles, `unbudgeted_drained` at zero,
    and the node still rooted.
  - In `fault_tests.rs`, failing the node allocation of the rooted publication ends the child
    through the allocation-failure path with nothing rooted, beside a success control and a
    negative control.
  - Publishing a candidate for a text that is already rooted frees the candidate exactly
    once, returns the rooted node, and counts neither an allocation nor a hit for the
    candidate.
- **Counters:** `interned_strings_use_the_immortal_count_without_rc_traffic` passes
  unchanged. A VM test that loads one literal a thousand times in one machine records at most
  one immortal allocation, reads the root at most once, and moves `retains` and `releases`
  by zero for literal handles.
- **Bounded retention:** a program with literal texts unique to the test runs on 64
  sequential fresh threads and in 64 successive machines on one thread. Every run's handle to
  each text is `ptr_eq` to the first run's, summed `immortal_allocations` equals the distinct
  literal count on the first run and zero afterwards, and nothing grows with thread or
  machine count.
- `clippy::undocumented_unsafe_blocks`, denied workspace-wide, requires a `SAFETY` comment
  naming the no-write invariant on each new `unsafe impl`.
- `cargo fmt --all`, `cargo clippy --all-targets --locked -- -D warnings`, the same Clippy run
  with `--features stack-profile`, `cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings`,
  `cargo test --locked`, the documentation tests, `pnpm --dir site check` and
  `node scripts/generate_agent_reference.mjs --check` are clean.

## Rationale

The design has to meet four requirements at once:

1. No destructor order may free a node that a `'static` value can reach.
2. A literal load must stay free of count traffic.
3. Retained memory must not grow with threads or machines.
4. The public API must stay as it is.

Freeing anything requires knowing that no handle remains. With `Value` public and `'static`,
that knowledge can come only from counting (which breaks the second requirement), from
walking values at every exit (which makes the first depend on an unchecked list), or from a
lifetime or a sealed module (which breaks the fourth). Never freeing is the only choice that
meets all four. Having chosen it, rooting the node makes the retention true rather than
accidental, and sharing one node per text keeps it bounded.

Each precedent is one of these positions, and each works because of an ownership boundary
Wizzy has or lacks:

- **Lean 4.** Ullrich and de Moura, "Counting Immutable Beans" (IFL 2019, `cited`), §7.2:
  "Persistent values are never deallocated and do not even need a reference counter", used
  for "values that are created at program initialization time and remain alive until
  program termination". Lean's runtime marks them with `m_rc == 0` (`lean_is_persistent` in
  `lean.h`). That is this record's lifetime, and the paper's rule that "from persistent
  values, we can only reach other persistent values" holds here because a literal node's
  payload is text.
- **Koka.** `kklib.h` initializes static objects with `KK_HEADER_STATIC`, starting "with a
  stuck refcount (RC_STUCK)", and objects whose count becomes sticky are never freed
  (`cited`). Perceus (Reinking, Xie, Leijen and Swierstra, PLDI 2021) encodes thread-shared
  counts as negative so one inlined test sends both cases to the slow path. The garbage-free
  result covers counted values, not static data.
- **CPython.** PEP 683 (final, Python 3.12, `cited`) marks immortal objects with a sentinel
  refcount and makes "the runtime ... explicitly responsible for deallocating all immortal
  objects during finalization, unless statically allocated". CPython can free at
  finalization because it owns interpreter shutdown. A Rust library embedded in someone
  else's threads owns no such moment, which is the fact that sinks the thread-exit repair.
- **JVM.** JLS §3.10.5 requires that "a string literal always refers to the same instance of
  class String", across classes and packages. JVMS §5.1 derives a string constant by
  returning the instance `String.intern` already holds for identical code points
  (`cited`). JVM literals are process-wide and shared across threads, as here. The JVM can
  reclaim them because it traces, and Wizzy's ADR-0032 has no tracer.
- **Lua.** Interns short strings in `G(L)->strt`, shared by every coroutine of a state and
  freed by `close_state` (`cited`). That is the per-machine pool, sound in Lua because hosts
  hold stack indices, not values.

Miri's leak rule decides the mechanism for G-026. The Miri README says: "when there is
memory still allocated at the end of the execution, and that memory is not reachable from a
global `static`, Miri will raise an error." A rooted node is reachable along the path
`static` root, table allocation, node pointer, and its text buffer pointer, so neither of
the two reported allocations remains a leak. LeakSanitizer, which G-026's AddressSanitizer
run uses, treats global variables as part of its root set by the same rule. A model of both
layouts was run with the same Miri build the batch-6 record used (0.1.0, `e7769602ac`,
2026-08-24), outside the repository and not retained (`tested` on a model):

- A node held only by a `thread_local!` map is reported as a leak on the main thread and on
  a spawned thread.
- The same node held by a `static` root passes.
- Two threads reading one rooted node's `Cell` count word pass across 16 schedules.
- Two threads writing it are reported as a data race.

The retained evidence is the Acceptance command itself.

Four costs are accepted rather than argued away.

1. **Memory is never returned before exit.** A process that executes ever-changing programs
   keeps every literal text it has run, so its retained bytes have a positive slope in
   distinct source history. Today that host is `wzi repl`, where the growth is bounded by the
   literal text of entries that reached execution, including failed ones.
2. **Machine start-up takes a process-wide lock** once per literal per machine. Concurrent
   host threads starting machines contend on it.
3. **The unsafe TCB gains a cross-thread invariant.** Any future write to an immortal header,
   such as promoting an immortal to an atomic count or profiling in the header word, becomes
   a data race that only the scheduled Miri job and the cross-thread test detect.
4. **The cross-thread counter meaning changes.** A host that runs machines on several threads
   sees hits where it saw allocations.

## Revisit if

- **Growing long-lived host.** A production host in this repository runs guest code for its
  lifetime from sources that change: `serve`, the language server, an MCP tool, run-on-save,
  or a hosted runner. G-024's retention method then shows a positive slope in rooted literal
  bytes against operation count while the live project size is fixed. A superseding record
  then weighs a machine-bound `Value` lifetime or per-program ownership against that
  measurement.
- **Header write.** An immortal kind needs a header write after publication.
- **Lock contention.** A measured multi-threaded host workload spends a material share of
  machine start-up waiting on the root's lock, which would justify a sharded table under the
  same ownership.
- **Unloadable library.** `wizc` becomes a library that hosts load and unload repeatedly,
  where a process-lifetime root outlives its code.
- **Miri rule change.** Miri or LeakSanitizer stops treating memory reachable from a `static`
  as live. The Acceptance command then fails and names the change.
