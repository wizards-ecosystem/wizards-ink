# Native yield and resume: tree proofs and arena handoff

- Date: 2026-09-23
- Lifecycle: implementation record
- Status: implemented and tested on `lane/native-yield` from base `1458d1c`

This record explains why the native tier printed a different answer from the VM for the
`alloc_churn` memory workload, what repaired it, and how the repair is tested. The native
tier printed `5116105088` where the VM prints `7060302700`. A tree-construction proof
trusted a function call's result across a scheduler yield, after the VM had handed that
result back in a different representation. The same yield boundary also made a native tree
loop quadratic once it outlived its scheduling quantum, which is why the memory gate could
not run `deep_drop` either. Both defects came in with `583a4a2` (2026-09-05, "Implement
declared guest-call budgets and native continuations") and are repaired here.

## Terms

- A *native state* (`NativeState`) runs compiled code for one VM frame and the calls it
  makes. Each state owns a *tree arena*: one append-only buffer that holds the fields of
  recursive structs and enums, addressed by 64-bit *handles* (a schema index and a field
  offset).
- A *region entry* is an instruction at which the VM may start native code in a fresh
  state, importing every register from its VM frame (`NativeProgram::supports_region`).
- A *quantum* is the scheduler's fuel, 4,000 units spent at call entries and loop
  back-edges. When it runs out, native code *yields*: the VM exports the native
  continuation into VM frames (`export_native`) and runs the scheduler's turn.
- A register's *tag* records its representation. `SLOT_TREE_OBJECT` means the payload is a
  handle into the state's own arena; `SLOT_OBJECT` means it is an index into the state's
  object table.

## Root cause

The functions named below are as they were at `61e2335`, and they are unchanged at `1458d1c`.

1. The quantum runs out inside the native recursion of `build`, and `run_chunk` returns
   `NativeChunk::Yielded`. `step_native` exports the continuation. Each tree register
   becomes a `NativeObject::Tree` that still points at the exporting state's arena, and the
   state is dropped.
2. Since `583a4a2` the instruction after every native call is a region entry. A caller
   frame therefore resumes after its callee returns by importing into a fresh state with a
   new arena (`import_native`, `start_region`).
3. `insert_native_object` keeps `SLOT_TREE_OBJECT` only for a tree in the importing
   state's own arena. The subtrees built before the yield live in another arena, so they
   arrive tagged `SLOT_OBJECT` with an object index as their payload.
4. `build` then constructs `Node(value, left, right)`. The construction fast path in
   `emit_tree_construct_schema` omitted the tag check for every operand that
   `guaranteed_tree_value` proved to be a tree. That proof accepted any result of a call to
   a natively compiled function with an aggregate result, and it never looked for a region
   entry between the call and the use.
5. The fast path stored the object index, 0 or 1, as a tree handle. Handles 0 and 1
   decode to schema 0, which is `Option::None`, so `sum` read both subtrees as empty. In the
   three-round shape of the workload the third round contributed its root value 3 and
   nothing else.

The earlier suspicion, recorded with the refused run of 2026-09-22 in
[the benchmark record](../../benchmarks/memory/RESULTS.md), was that a deferred-drop drain
reallocated the arena while the JIT's append window was unsynced. The probes below rule
it out: every wrong field was an object index written through the unchecked fast path.

## Evidence

The probes were uncommitted and are retained in the lane's scratch directory. One JIT
probe called a helper from the construction fast path whenever an operand whose check the
proof had removed did not carry a tree tag. A runner mode printed the output of three
tiers: the VM, the native arena tier, and the native run with memory counters, which
turns the arena tier off.

| Program | VM | Native | Counted | Unchecked non-tree stores |
| --- | ---: | ---: | ---: | ---: |
| `alloc_churn`, 2 rounds | 1397077 | 1397077 | 1397077 | 0 |
| `alloc_churn`, 3 rounds | 2619903 | 1397080 | 2619903 | 11 |
| `alloc_churn`, 200 rounds | 7060302700 | 5116105088 | 7060302700 | 878 |

Every one of the 11 stores was at `build` bytecode 29, register 6 or 7, tag 5, value 0x0
or 0x1, an object whose tree lived in another arena, and a stored handle that decodes to
enum 0, variant 1, no fields. The event log shows the order directly: the third quantum
ends inside round 3's `build`, and each caller frame imported at its resume point is
followed at once by an unchecked store.

The failure needs sparse yields because it needs two things at once. A quantum must end
inside the recursive construction, and the resumed construction must have room in its
fresh arena, since without room it takes the helper, whose own tag check refuses.

- At a quantum of 4e9 nothing yields, so no tree is ever foreign.
- At a quantum of 7, 1,200 constructions met a foreign operand. All 1,200 lacked room
  (capacity at most 4), so the VM built them correctly.
- At the default 4,000, fresh arenas had room: some had received the program's recycled
  high-water buffer (capacity 16 or 64 at length 0), and others had grown by building the
  right subtree natively after the import.

Before `583a4a2`, at `03bca09`, a yield kept the native state resident, so a continuation
resumed in the same state and arena, and only the call instruction itself was a region
entry. A call result was always delivered inside one arena, and the proof held.
`guaranteed_tree_value` has the same text on both sides of that commit.

## The quadratic tree loop

With the proof repaired alone, `alloc_churn` agrees, but the native `deep_drop` does not
finish. After its first yield, every iteration of `build`'s loop re-entered native code at
the loop header in a fresh arena. The loop-carried chain arrived as a foreign or packed
object, construction refused, and each round trip converted the whole chain. Release
timings of the three-tier probe run on shortened copies of the workload:

| Nodes | Time |
| ---: | ---: |
| 5,000 | 1.4 s |
| 10,000 | 12 s |
| 20,000 | 52 s |
| 40,000 | 220 s |

The committed workload builds 1,000,000 nodes. Its native run did not finish in 240 s at
`61e2335`, and the runner would have stalled there even without the wrong answer.

## The repair

Both parts are `implemented` and `tested`.

**A tree proof stops at a region entry.** `guaranteed_tree_value` now rejects every step
from a use back to its producer, including the step from a `Load` back to its `Store`,
when some path from the producer to the use keeps the register, by the kill set, across a
region entry (`entry_intervenes`). A call result is no longer a proof on its own, because
every native call's resume point is a region entry. A value the VM delivered is therefore
checked at the tier boundary before construction uses it. This restores
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md):
"absence of proof disables the optimization", and tree-specialized arguments "are checked
at an unproved tier boundary". Constructor producers inside one region keep the unchecked
fast path.

**A suspended continuation resumes with its arena.** When a yield or a spawn handoff
exports a continuation, `Vm::suspend_native` records the suspending state's arena on every
frame it exports (`Frame.native_arena`). `import_native` hands a frame's recorded arena to
the fresh state that resumes it (`NativeState::adopt_arena`, which asserts that the state
is fresh). Fallback, return and trap exits record nothing and keep fresh,
recyclable arenas, so a loop in a VM frame that keeps re-entering native code does not
grow one arena for its whole life. This keeps
[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)'s requirement
that a yield or continuation transfer preserve the live values.

The overseer reads the arena handoff as within ADR-0107's decision clauses: every active
state owns a distinct arena, simultaneously live states never share one, and a suspended
continuation's arena has exactly one owning state at a time: its frames hold only a record
of it until the state that resumes them adopts it. ADR-0107's rationale and the design documents called the arena
"state-local"; [the memory design](../design/memory.md) now states the handoff. The owner
may review that reading.

The "Native facts are pointwise" bullet of
[the compiler architecture](../design/compiler-architecture.md) stays accurate: it already
says that an unproved representation falls back before mutation, and the repaired proof
restores compliance with it. Its phrase "state-local append-only arenas" reads correctly
under the one-owner reading; that file belongs to another lane and is unchanged here.

## Tests

| Test | Layer | What it shows |
| --- | --- | --- |
| `a_call_result_the_vm_delivered_is_checked_before_tree_construction` | `crates/wizc/src/native.rs` | A caller resumed at its call's resume entry with a result from another arena exits to the VM at the construction, with the arena untouched and the value intact |
| `a_call_result_delivered_in_the_same_state_constructs_in_its_arena` | same | The same call completed inside one state constructs natively |
| `tree_proofs_stop_at_native_region_entries` | same | The proof holds with no entry between producer and use, fails at an entry on the way or at the use, and fails for the compiled caller's call result |
| `a_suspended_continuation_resumes_its_trees_in_their_arena` | `crates/wizc/src/native/continuation/tests.rs` | A tree loop that yields and resumes with its arena keeps its tree's exact handle and storage and finishes natively; without the arena it exits to the VM before any mutation |
| `every_memory_workload_agrees_natively_and_on_the_vm` | `crates/wizc/tests/memory.rs` | Every `benchmarks/memory/*.wzi` workload prints the VM's output natively and in the counted run at the default quantum, with native hot paths required |
| `a_tree_loop_that_outlives_its_quantum_stays_linear` | same | Doubling a yielding tree loop from 8,000 to 16,000 links costs less than three times as much |
| `a_trap_after_a_suspended_tree_loop_matches_the_vm` | same | An overflow trap after a tree loop that crossed several quanta gives the VM's output and failure |
| `a_cancelled_task_with_a_suspended_tree_loop_matches_the_vm` | same | A task suspended inside a tree loop and cancelled by a failing sibling gives the VM's output and failure |

The two negative controls ran in an isolated export of the tested commit, one edit at a
time. With the base's tree proof restored there, meaning no region-entry check and a call
result accepted as a tree, `a_call_result_the_vm_delivered_is_checked_before_tree_construction`
fails: the caller completes the construction on the unchecked path and first exits at its
return (instruction 3) instead of at the construction (instruction 2).
`tree_proofs_stop_at_native_region_entries` fails at its first region-entry case, and the
same-state counterpart still passes. With the arena handoff at
import removed instead, `a_tree_loop_that_outlives_its_quantum_stays_linear` fails in a
debug build: 8,000 links take 48.5 s and 16,000 take 249.7 s, where the repaired tier
finishes each in well under a second.

## Measurements and what remains

The memory gate ran to completion at this change on 2026-09-23. Every output equals its
reference and the instrumented check passes; the gate does not hold, because four rows
miss the 1.5× threshold. [The benchmark record](../../benchmarks/memory/RESULTS.md) holds
that run, every row against the 2026-09-02 record, and interleaved timings of the base and
this change, which show the repair moving only `alloc_churn` and `deep_drop`.

- The native timings of four workloads miss the 1.5× threshold for a reason this repair
  does not touch. At `61e2335`, before the repair, `alloc_churn` ran natively in 42 to 43
  ms per iteration with no yields at all (a quantum of 4e9), against 2.05 ms in the
  2026-09-02 record. The guest allocation counters match that record, apart from the
  deferred-drop turn accounting that ADR-0140 changed at teardown, so the cost is in
  execution, not allocation. The regression is not attributed here.
- No test isolates the fallback, return and trap exits' fresh arenas. The property holds by
  construction: only the yield and spawn handoff arms of `step_native` record an arena.
- `import_native` keeps a branch that reuses a state already stored on its frame, followed
  by `clear_all`. No path reaches it, because every exit from `step_native` exports and
  drops its state; removing it is a separate cleanup.
