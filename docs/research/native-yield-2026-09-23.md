# Native yield and resume: tree proofs and arena handoff

- Date: 2026-09-23
- Lifecycle: implementation record
- Status: implemented and tested on `lane/native-yield` from base `1458d1c`

On 2026-09-27 the arena handoff this record describes is superseded by the resident
yielded state of the native-cost record, `docs/research/native-cost-2026-09-27.md` on
`lane/native-cost`.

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

The probes were never committed. Their patch, programs and logs are retained outside the
tree, in the round-2 task record's `evidence-native-yield/` directory with a checksum
manifest; a number below with no log there says so. One JIT probe called a helper from
the construction fast path whenever an operand whose check the proof had removed did not
carry a tree tag. A runner mode printed the output of three tiers: the VM, the native
arena tier, and the native run with memory counters, which turns the arena tier off.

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
fresh arena, since without room it takes the helper, whose own tag check refuses. The
counts below come from the three-round shape (`alloc3.wzi`, the workload with 3 rounds
instead of 200, VM output `2619903`):

- At a quantum of 4e9 nothing yields, so no tree is ever foreign.
- At a quantum of 7, 1,200 constructions met a foreign operand. All 1,200 lacked room
  (capacity at most 4), so the VM built them correctly.
- At the default 4,000, 11 constructions stored a foreign operand unchecked. Fresh arenas
  had room: some had received the program's recycled high-water buffer (capacity 16 or 64
  at length 0), and others had grown by building the right subtree natively after the
  import.

Before `583a4a2`, at `03bca09`, a yield kept the native state resident, so a continuation
resumed in the same state and arena, and only the call instruction itself was a region
entry. A call result was always delivered inside one arena, and the proof held.
`guaranteed_tree_value` has the same text on both sides of that commit.

## The quadratic tree loop

With the proof repaired alone, `alloc_churn` agrees, but the native `deep_drop` does not
finish. After its first yield, every iteration of `build`'s loop re-entered native code at
the loop header in a fresh arena. The loop-carried chain arrived as a foreign or packed
object, construction refused, and each round trip converted the whole chain. Release
timings of the three-tier probe run on shortened copies of the workload, observed on
2026-09-23; their log was not retained, and only the four shortened programs were:

| Nodes | Time |
| ---: | ---: |
| 5,000 | 1.4 s |
| 10,000 | 12 s |
| 20,000 | 52 s |
| 40,000 | 220 s |

The committed workload builds 1,000,000 nodes. Its native run was observed not to finish
in 240 s at `61e2335` (no log was retained), and the runner would have stalled there even
without the wrong answer. The no-handoff negative control below, rerun from a proven fresh
build on 2026-09-27, shows the same growth in a debug build.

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
is fresh). Fallback, return, trap and resource-limit exits record nothing, so a loop in a
VM frame that keeps re-entering native code after a fallback starts each entry in a fresh,
recyclable arena. A yielding continuation is different: its arena is append-only and now
lives as long as the continuation, so a native loop that yields and keeps building
transient trees grows one arena for its whole life, as it did at `03bca09` when the state
stayed resident. The base already preserved live values across a yield by converting
them; the handoff preserves their representation as well. `import_native` always starts
the resumed state fresh: the branch that reused a state stored on its frame could not be
reached, and it is removed together with `clear_all`, the only operation that shrank an
arena.

The owner accepted the arena handoff as within ADR-0107's decision clauses on 2026-09-26:
every active state owns a distinct arena, simultaneously live states never share one, and
a suspended continuation's arena has exactly one owning state at a time. Two points sit
beside that reading, and the owner decided both on 2026-09-26:

- **Growth.** A yielding native continuation keeps one append-only arena for its whole
  life, as above. ADR-0107 bounds reuse, not the life of one arena. The owner decided that
  a yielding continuation's arena growth will be reclaimed at safe points; that is a
  follow-on contract, not this change.
- **A new holder.** Between suspension and resumption the exported frames hold a record
  of the arena (`Frame.native_arena`), a holder ADR-0107 does not name. ADR-0107 returns
  storage "only when the final shared aggregate handle dies"; a frame that unwinds or
  finishes without importing keeps the arena alive past its last aggregate handle until
  the frame drops. That delay is bounded by the frame's life. The owner decided that
  ADR-0107 will name the frame's arena record as a holder; that edit is made when this
  change is integrated.

ADR-0107's rationale and the design documents called the arena "state-local";
[the memory design](../design/memory.md) now states the handoff.

The "Native facts are pointwise" bullet of
[the compiler architecture](../design/compiler-architecture.md) stays accurate: it already
says that an unproved representation falls back before mutation, and the repaired proof
restores compliance with it. Its phrase "state-local append-only arenas" reads correctly
under the one-owner reading; that file belongs to another lane and is unchanged here.

## Tests

The tests through the VM measure an arena by the buffer the compiled program's field pool
holds after the run. The pool keeps the largest arena buffer released to it, so its
capacity is at least the number of fields one arena held. A quantum builds at most 4,000
links or tree nodes, so without the handoff, where every resume starts a fresh arena, no
arena holds more than one quantum's trees. Each bound below is in fields: a chain link
has one field and a tree node two, so a 20,000-link chain is 20,000 fields and a
depth-15 tree of 65,535 nodes is 131,070. The cancelled chain's bound is 8,000 fields,
twice one quantum's links. Without the handoff the controls below stay at 4,096 or 8,192,
under every bound.

| Test | Layer | What it shows |
| --- | --- | --- |
| `a_call_result_the_vm_delivered_is_checked_before_tree_construction` | `crates/wizc/src/native.rs` | A caller resumed at its call's resume entry with a result from another arena exits to the VM at the construction, with the arena untouched and the value intact |
| `a_call_result_delivered_in_the_same_state_constructs_in_its_arena` | same | The same call completed inside one state constructs natively |
| `tree_proofs_stop_at_native_region_entries` | same | The proof holds with no entry between producer and use, fails at an entry on the way or at the use, and fails for the compiled caller's call result |
| `an_adopted_arena_keeps_tree_handles_and_a_fresh_one_refuses_before_mutation` | `crates/wizc/src/native/continuation/tests.rs` | At the state level, with the import replayed by hand: a tree loop that yields and adopts its arena keeps its tree's exact handle and storage and finishes natively; given the same frame without the arena, it exits to the VM before any mutation |
| `a_suspended_continuation_resumes_its_trees_in_their_arena` | same | Through the VM (`suspend_native`, `Frame.native_arena`, `import_native`): a 20,000-link chain that crosses five quanta prints the VM's output and ends in one arena of at least 20,000 fields |
| `every_frame_of_a_suspended_recursion_resumes_in_its_arena` | same | A recursive builder of a depth-15 tree, 65,535 nodes, yields mid-recursion, prints the VM's output and ends in one arena of at least 131,070 fields, the whole tree; nested frames resume in the arena, and the root-only control fails it |
| `a_resource_limit_after_a_resumed_recursion_unwinds_in_its_arena` | same | The same builder under a call-depth limit of 64 builds its tree in one arena of at least 131,070 fields across its yields and then fails with the VM's resource-limit report |
| `a_trap_after_a_suspended_tree_loop_unwinds_in_its_arena` | same | An overflow trap after a 20,000-link loop gives the VM's failure, after the loop built its chain in one arena of at least 20,000 fields |
| `a_cancelled_task_with_a_suspended_tree_loop_unwinds_in_its_arena` | same | A task cancelled inside a tree loop by a failing sibling gives the VM's failure, after its arena passed 8,000 fields, more than one quantum's links fill, and before it reached the 2,000,001 fields of a finished chain (its capacity is 32,768) |
| `every_memory_workload_agrees_natively_and_on_the_vm` | `crates/wizc/tests/memory.rs` | Every `benchmarks/memory/*.wzi` workload prints the VM's output natively and in the counted run at the default quantum, with native hot paths required |
| `a_tree_loop_that_outlives_its_quantum_stays_linear` | same | Over five interleaved runs each, the fastest 4,000,000-link run of a yielding tree loop takes less than three times the fastest 2,000,000-link run plus 2 ms; doubling the chain doubles linear work and quadruples quadratic work |
| `a_trap_after_a_suspended_tree_loop_matches_the_vm` | same | The trap program gives the VM's output and failure natively and in the counted run; this shows agreement, not the arena path |
| `a_cancelled_task_with_a_suspended_tree_loop_matches_the_vm` | same | The cancellation program gives the VM's output and failure natively and in the counted run; this shows agreement, not the arena path |

The spawn handoff has no arena test, because its record cannot change what a run shows.
It is reachable: a native loop that spawns suspends through `suspend_native`, the same call
the yield takes. But native code constructs trees only in direct bodies, which cannot
spawn, so the spawning frame builds nothing in the arena after it resumes. A probe that
held a tree across a native spawn printed the VM's output.

The negative controls ran in isolated `git archive` exports of the tested commit, one
edit at a time. With the base's tree proof restored in an export of `2e3fd7f`, meaning no
region-entry check and a call result accepted as a tree,
`a_call_result_the_vm_delivered_is_checked_before_tree_construction` fails: the caller
completes the construction on the unchecked path and first exits at its return
(instruction 3) instead of at the construction (instruction 2).
`tree_proofs_stop_at_native_region_entries` fails at its first region-entry case, and the
same-state counterpart still passes.

The arena and root controls were rerun on 2026-09-27 in exports of `6f8d2f0`, with debug
builds. Each export was built from scratch in its own new target directory, after an
unchanged export of the same commit passed all six tests, and each control's test
executables differ by hash from the unchanged build's:

- **Without the arena handoff at import**, all five tests through the VM fail. Their
  arenas reach 4,096, 8,192, 8,192, 4,096 and 4,096 fields of capacity, and the chain,
  trap and cancellation runs take 278 s, 289 s and 402 s.
  `a_tree_loop_that_outlives_its_quantum_stays_linear` is stopped after 900 s without
  finishing.
- **With the arena recorded only on the suspended continuation's root frame**, all five
  tests through the VM fail with the same capacities, so each program's loop or recursion
  runs in a nested frame. The linear test is stopped after 900 s without finishing.

In an export of `0138533`, with the handoff kept but the whole arena copied at every
adoption, a quadratic path whose cost per quantum is one memory copy of the arena, the
five arena tests pass and the linear test fails: 2,000,000 links take 1.39 s and
4,000,000 take 5.91 s.

## Measurements and what remains

The memory gate ran to completion at this change on 2026-09-23. Every output equals its
reference and the instrumented check passes; the gate does not hold, because four rows
miss the 1.5× threshold. [The benchmark record](../../benchmarks/memory/RESULTS.md) holds
that run, every row against the 2026-09-02 record, and interleaved timings of the base and
this change. Those timings show `alloc_churn` moving and the other five rows run at both
unchanged. `deep_drop` was not run at the base; its repair rests on the unretained 240 s
non-finish and scaling table above and on the debug-build arena control rerun on
2026-09-27.

- The native timings of four workloads miss the 1.5× threshold.
  - Unique COW mutation, green-thread fan-out and same-frame reuse run equal at the base
    and at this change in the retained interleaved timings, so their gap predates it.
  - For `alloc_churn`, an unretained observation at `61e2335`, before the repair, puts 42
    to 43 ms per iteration with no yields at all (a quantum of 4e9) against 2.05 ms in the
    2026-09-02 record. The change measures 73.7 ms interleaved and 87.9 ms in the gate, so
    that observation covers about half of the gap. The rest is not isolated, including the
    cost of yields and of the tag checks the repair restores where a call result meets a
    construction.
  - The guest allocation counters match that record, apart from the deferred-drop turn
    accounting that ADR-0140 changed at teardown. The tree arena is representation
    storage outside those counters (ADR-0107), so matching counters do not locate the
    cost. The regression is not attributed here.
- No test isolates that the fallback and return exits record no arena. The property holds
  by construction: only the yield and spawn handoff arms of `step_native` call
  `suspend_native`.
- While these tests were written, a function that tests `pair.left != None` on the leaf a
  recursive tree builder returns printed `1` natively where the VM prints `0` (probe
  `d1.wzi` at `1458d1c`, retained with the evidence). This change's code does the same:
  its test template with a depth-0 tree printed `true 1` natively and `true 0` on the VM.
  The defect predates this change and is not diagnosed or repaired here; the chain tests
  build a depth-1 tree so that they do not depend on it.
