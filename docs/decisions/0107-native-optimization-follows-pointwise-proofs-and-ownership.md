# ADR-0107: Native Optimization Follows Pointwise Proofs and Ownership

- Status: accepted
- Extended by: [ADR-0145](0145-wir-m-states-every-move.md) (ownership class becomes an instruction-aligned fact and replaces register resource masks)
- Amended by: [ADR-0180](0180-two-engines-with-separate-jobs.md) (the rules at the VM boundary describe the hot-region tier until ahead-of-time native replaces it)
- Amended by: [ADR-0216](0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md) (the tree arena, its field buffer pool, packed chains and their uncounted reuse are gone: native code holds the VM's counted blocks)
- Amended by: [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) (the rules at the VM boundary end when the hosted tier is deleted; executables have no VM boundary)
- Date: 2026-08-30
- Amends: [ADR-0086](0086-native-execution-holds-the-performance-gate.md)

## Problem

The native tier needs representation facts that are stronger than a register's eventual
type. A WIR-M temporary may be reused by unrelated expressions, so a fact learned from a
later assignment does not prove the representation produced by an earlier instruction.
Treating that mutable register fact as instruction-local caused an integer produced at one
site to be projected as an aggregate wrapper. The ordinary differential corpus did not
contain the exact reuse shape.

The recursive aggregate benchmark exposed a separate lifetime error in optimization. Its
native tree representation is one append-only field arena per VM state. Every fresh state
dropped the arena's capacity, so repeated calls regrew and copied the same multi-megabyte
host buffer even though the compiled program was reused. Guest allocation counters could
not identify that cost because the buffer is representation storage, not a guest object.
The retained five-sample gate consequently missed its 1.5x bound on recursive allocation
churn while all six other rows held.

Both failures came from optimizing at the wrong boundary: one proof lived too long, while
one allocation lived too briefly.

## Decision

**A native representation optimization must consume an exact pointwise compiler fact, and
representation storage may be reused only when its ownership has ended.**

- WIR-M records an optional scalar representation for each instruction result. The vector
  is instruction-aligned through every memory rewrite. A function or closure result uses
  its checked declared result representation. Register-wide scalar facts may guide later
  code, but never retroactively prove an earlier producer.
- Direct-call result tags and aggregate projections trace exact producers through copies,
  locals, parameters, and declared results. Unknown, overwritten, or non-scalar producers
  remain tagged; absence of proof disables the optimization. Textual recency is not a
  producer proof across a branch: producer tracing requires a unique reaching assignment
  in the WIR-M control-flow graph, including when it follows a value through a local.
- A normal native return publishes every parameter back to the VM register window before
  frame delivery. This is the boundary at which `inout` parameters become caller
  writebacks. Taking a place leaves the language-level `Unit` hole in its root across a
  native exit; a trapping return publishes neither a writeback nor a fabricated value.
- Native register authority is explicit. A specialized direct frame lives in its machine
  window and never calls a helper bound to the root `NativeState` register vector. The one
  construction helper available there receives the active pointer and count and validates
  that complete window before use. Any other dynamic representation exits to the VM before
  mutation. Tree-specialized call arguments are checked at an unproved tier boundary, and
  a direct result is accepted only when its tag matches the declared scalar result or an
  owned aggregate representation.
- A native borrow keeps its representation-specific borrowed tag. Reconstructing its VM
  owner requires both the same handle and the corresponding owned tag, so unrelated arena
  families with equal numeric handles cannot acquire the borrow.
- A direct body may cache a tree field base only when a transitive fixpoint proves that it
  and every direct callee are read-only over the tree arena. Aggregate construction,
  mutation, spawn, an indirect call, or an unknown call invalidates that proof.
- A guarded constant return may bypass machine-frame depth work only after the call has
  performed its required fuel and yield transition. It represents the proved call result,
  not permission to skip scheduler observations. A speculative direct call that exits for
  VM re-execution restores its caller's pre-call fuel; the VM then charges the call once.
  Yielding and trapping calls keep the fuel they actually consumed.
- A yielded direct call snapshots the exact parent and child register windows plus the
  call's argument range. Completion consumes that range before publishing the result, just
  like synchronous delivery. Snapshot buffers return to a state-local pool and are reused
  in proportion to peak suspended depth. If a later frame cannot join the staged unwind,
  VM fallback discards the whole staged child and restores the outermost call instruction
  with its arguments and fuel intact.
- Every active `NativeState` owns a distinct append-only tree storage arena. A compiled
  `NativeProgram` retains at most one cleared high-water field buffer. Storage returns its
  buffer through a weak pool link only when the final shared aggregate handle dies. If the
  program is gone or the pool is already borrowed, destruction drops the buffer normally.
  Simultaneously live states never share a buffer.
- Arena reuse is invisible to guest allocation, retain/release, COW, and free counters.
  It cannot inspect source names, checksums, benchmark paths, or workload shapes.
- Compact list/map materialization uses the heap's checked COW boundary; it never forges a
  mutable payload reference from a shared handle. JIT append windows are available only to
  unique representations, initialize each element before publishing a longer view, and
  validate lengths, capacities, stable tree pointers, handle widths, and suspended register
  windows in release builds before Rust reconstructs a slice or extends a `Vec` length.
- Native tree import, cross-arena transfer, and guest materialization use explicit
  worklists. Import validates the complete scalar/schema plan before appending anything,
  and cross-arena transfer uses that same path rather than a second recursive copier.
- Compact native task records retire when their final native handle dies and reuse a free
  slot. Materializing a task first moves its observable result into the ordinary guest heap,
  and a successful native join consumes its task argument at the same boundary as the VM,
  so retirement cannot invalidate an escaping `Task` value and sequential spawn/join work
  is bounded by peak concurrency rather than lifetime spawn count.
- A static map-cardinality estimate is an allocation hint, not authority to reserve its
  entire numeric bound. Native map growth caps each speculative reserve at ordinary
  geometric growth before inserting, so one large key cannot turn one entry into an
  unrelated multi-gigabyte allocation.

> **Ownership note, 2026-09-26.** A native continuation suspended by a scheduler yield or a
> spawn handoff holds its tree arena in a record on its VM frame until exactly one state
> resumes it and adopts the arena, so an arena has one holder at a time and live states still
> never share a buffer ([native yield record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-yield-2026-09-23.md)). The
> owner decided the same day that such an arena is reclaimed at safe points, when no tree
> from it is live in the continuation's frames; that change is not yet delivered. This note
> changes nothing else this record decides.

> **Ownership note, 2026-09-27.** The frame record of the 2026-09-26 note is gone: a native
> state suspended by a scheduler yield now stays resident across the turn with its tree arena,
> so the resident state is the arena's one holder and live states still never share a buffer
> ([native cost record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md)). Reclaiming a long-lived
> continuation's arena at safe points remains decided and not yet delivered. This note changes
> nothing else this record decides.

## Rationale

Instruction-local facts match SSA's proof boundary even though WIR-M uses reusable
register numbers. Unknown is deliberately contagious: retaining a tag or crossing the VM
boundary costs time, while inventing a representation fact changes meaning.

The tree arena already has state-local append-only semantics. Keeping one released buffer
with the compiled program is ordinary arena high-water reuse, not a second allocator or a
guest free list. The final storage handle is the exact ownership event: returning it
earlier would alias live aggregates, and returning it later would repeat host allocation.
One retained buffer bounds the number of cached allocations while concurrent states keep
their isolation.

The native ABI is trusted code, but trust does not turn debug assertions into a safety
boundary. Release-time validation converts a bad generated window into a compiler failure
before Rust is asked to assume initialized memory. Safe COW materialization also makes the
alias condition executable instead of leaving it as an informal caller promise.

A machine register number is meaningful only with its register window. Treating it as an
index into the root window let a helper modify the caller while reporting success to an
unchanged direct child. Refusing that authority mismatch before the helper call is both the
transaction boundary and the representation guard; accepting an uninitialized result and
re-tagging it from the function signature would only hide the same violation.

Runtime aggregate depth is not syntax nesting. A legal value may be far deeper than the
parser limit, so conversion cannot borrow safety from a frontend's oversized host stack.
The shared iterative transfer path is exercised at 20,000 nodes on a 1 MiB thread.

The executable counterexamples for temporary reuse, native writeback publication, borrowed
arena identity, VM-imported aggregate direct calls, direct result tags, compact-task
retirement, suspended argument delivery and partial unwind abandonment, bounded map
preallocation, the type-first generated native/VM differential test, simultaneously live
VM test, pool lifetime tests, and the retained schema-2 performance record jointly gate
the decision.
Native semantic tests run with production representation optimizations enabled; tests that
assert guest memory counters enable tracking explicitly. The 2026-08-30 five-sample record
holds all seven rows; recursive allocation churn measures 0.839x its Go reference with
identical output and unchanged guest counters.

## Revisit if

A moving or compacting native aggregate representation replaces the append-only arena, or
native compilation adopts SSA values through the whole WIR-M boundary. A replacement must
preserve pointwise proof provenance, simultaneous-state isolation, scheduler observations,
guest counters, the differential fixtures, and a retained performance-gate record.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).** An executable links no VM, so nothing in it publishes to a VM register window, exits to the VM, or restores fuel for VM re-execution. The rules of this record that govern that boundary (a native return publishing parameters to the VM window, VM fallback before mutation, restoring the caller's fuel on a speculative exit, VM fallback abandoning a staged unwind) apply to the hosted tier until ADR-0230 item 10 deletes it. The pointwise proofs and the ownership rules carry over to the ahead-of-time lowering unchanged.
