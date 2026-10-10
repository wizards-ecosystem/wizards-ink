# Native execution cost: direct calls, spawns, resident yields and loop registers

- Date: 2026-09-27
- Lifecycle: implementation record
- Status: implemented and tested on `lane/native-cost` from base `b18b45c`; the quiet,
  pinned memory gate held at `eabd06d`, and one more run on the final tree is owed

On 2026-10-03: the run owed above was made on the final tree on 2026-09-28 at `bd730d6`,
and it held every row (the 2026-09-28 entry of [the benchmark
record](../../benchmarks/memory/RESULTS.md), and What remains below).

This record explains why the native tier's memory-benchmark rows `alloc_churn`,
`green_fanout` and `cow_unique` ran 2x to 22x slower after `583a4a2` (2026-09-05,
"Implement declared guest-call budgets and native continuations"), what restores their
cost, and how the repair is tested. Four costs came in with that commit. Every guest call
left compiled code for a Rust trampoline. Every spawn and every scheduler yield exported
the whole native continuation to VM frames and imported it again into a fresh state. And
every trap exit published every register, which made the hot loop of `cow_unique` carry
29 values across its back edge instead of 8. The repair keeps
[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)'s trampoline as
the baseline and adds the direct paths that ADR allows once they keep its permit and
continuation law: calls between compiled bodies run as machine calls with their admission
counted inline, a spawn starts its task without leaving compiled code, a yielded
continuation stays on its frame, and a loop carries only what it changes. The quiet,
pinned memory gate held on every row at `eabd06d`, before the stack-bounds fix, where the
integration head without this change failed four rows; the final tree owes one more
quiet run (see Measurements).

## Terms

- A *direct body* is a function whose every operation the native tier compiles for direct
  execution, and whose calls go only to other direct bodies
  (`direct_body_candidates` in `crates/wizc/src/native.rs`).
- The *call trampoline* is `NativeProgram::run_chunk` in
  `crates/wizc/src/native/continuation.rs`: generated code returns a call request, and
  the trampoline admits the call, pushes a `NativeCallFrame` and enters the callee.
- A *resumable entry* is the generated function every compiled body has, entered with the
  state's register vector at any resume point. A direct body now also has a *direct
  entry*, called with its arguments in machine registers.
- *Admission* and *permit* are ADR-0137's: a call is admitted when the task's active call
  count is below the declared limit, and the admitted call holds a permit until it
  retires.
- A *quantum* is the scheduler's fuel, 4,000 units spent at call entries and loop back
  edges. A native state *yields* when it runs out.

## Causes

The diagnosis and its measurements are in the round-2 task record, `b1-measurements.md`
and `b1-diagnosis-plan.md` with their dumps and logs (outside the repository, with a
checksum manifest). They examined `12e1564`, `03bca09`, `583a4a2`, `61e2335`, `1458d1c`
and `b18b45c` with process cycle counts and deterministic event counts.

| Cause | Row | Evidence at `b18b45c` |
| --- | --- | --- |
| H1, every guest call leaves compiled code for the trampoline | `alloc_churn` | 818,800 call exits per run at every quantum; cycles at the maximum quantum rise from 13.4 M at `03bca09` to 266.4 M at `583a4a2` |
| H2, every spawn exports the parent and imports it into a fresh state | `green_fanout` | 100,000 suspends, 200,002 exports and 100,002 region imports per run; cycles 309 M to 1,417 M, independent of the quantum |
| H3 and H4, every yield exports the continuation and resumes it in fresh states, with VM-routed returns | `alloc_churn`, `cow_unique` | 127 region starts for `cow_unique` at quantum 4,000; 1,468 VM fallbacks per `alloc_churn` run at 4,000 against 1 at the maximum quantum |
| H8, loop-carried registers | `cow_unique` | the hot loop's back edge carries 29 block parameters, against 8 at `03bca09` |

The source of H8, which the measurement phase inferred but did not trace: `583a4a2` made
`trap_if` publish every register (`spill_all`) at each trap exit, so every register was
read inside every loop with an overflow check. The Cranelift frontend then kept those
registers live around the loop, and because the native tier seals all blocks after
emission, trivial block parameters the frontend would otherwise remove stayed on the loop
header.

## The repair

Each part is `implemented` and `tested`; the tests are in the next section.

**Loop registers (H8).** A fallback or other resumable exit publishes the registers its
instruction reads and those that may own a value, the same set a yield already published
(`NativeRegisters::published`). A trap publishes only the registers that may own a value
(`NativeRegisters::owners`), since nothing resumes there and the unwind reads only what it
releases. A loop header's forward entries meet in a preheader, so
its back edge is its only other predecessor. A resume entry gives the tag of every
register it proves initialized with a known scalar kind (`initialized_registers`,
`direct_scalar_kind_at`) that constant, instead of the tag loaded from memory. A cell
register, which holds a captured variable's cell, has no scalar kind of its own, whatever
the variable's type: before that rule a resume entry gave a region-carried cell of an
`Int` variable the `Int` tag, and the VM then read the cell's handle as the variable
(found by `every_corpus_program_runs_natively_like_the_vm`, which arrived with the
integration of `0bd4ae9`). After
emission, `remove_trivial_block_params` turns each branch on a constant into a jump, drops
the blocks nothing reaches, and removes every block parameter that one value, or one
constant, reaches on every edge except the parameter's own, until none is left. The hot
loop of the `cow_unique` shape now carries 3 parameters, the counter, the fuel and the
total.

**Direct calls (H1).** A direct body has a direct entry
(`direct_signature`, Cranelift's `tail` convention) that takes the fuel left, the calls it
may still admit and its arguments in registers, and returns the result with its tag and
the fuel left. A call site runs the direct entry when the remaining allowance admits the
call, the fuel outlasts the call's entry charge, and the destination owns nothing to
release (`emit_call` in `crates/wizc/src/native/calls.rs`); guarded-return summaries are
delivered inline on the same conditions. Every other call returns a request to the
trampoline, exactly as before. Machine recursion is bounded by host stack bytes, not by a
call count, and by the running thread's real stack. Each entry into compiled code sets a
stack floor (`direct_stack_floor`) at the higher of two addresses:
- `NATIVE_STACK_BUDGET` (256 KiB) below the entry, a quarter of the 1 MiB thread the
  host-stack tests use, which caps one entry's share of a large stack;
- the thread's lowest address plus a reserve. The address comes from
  `GetCurrentThreadStackLimits` on Windows, `pthread_getattr_np` on Linux and
  `pthread_get_stackaddr_np` with `pthread_get_stacksize_np` on macOS
  (`crates/wizc/src/native/stack.rs`; the macOS arm compiles there but no macOS run has
  tested it). Both bounds are cached per thread, and an entry whose stack pointer lies
  outside them, as on a fiber or a coroutine's stack, treats the bounds as unknown.
  On Windows the reported low bound is the reservation's base; above it lie the last
  page, the guard page and the 20 KiB stack guarantee Rust sets on every thread, 28 KiB
  that the 32 KiB guard covers with 4 KiB of margin, so a host that raises the guarantee
  above 24 KiB eats into it. On Linux glibc reports a spawned thread's stack above its
  guard, which the query adds again, conservatively; for the main thread it derives the
  region from `RLIMIT_STACK` at query time with no guard. Under `ulimit -s unlimited` the
  reported low bound is the end of the mapping below the stack, and the kernel's 1 MiB
  stack guard gap is not reported, so the 32 KiB guard does not cover it; a limit raised
  after `exec` can report a region that other mappings already use. Both need a nearly
  exhausted, very large main stack, and neither is handled. The reserve (`stack_reserve`)
  is `NATIVE_STACK_GUARD` (32 KiB, for guard pages and the platform's overflow handling),
  plus `NATIVE_HELPER_HEADROOM` (64 KiB, for the deepest runtime helper a direct frame
  calls between two checks, such as `stage_call` or the tree and heap helpers, which need
  at most 20 KiB in the debug build on Windows, as measured below), plus the largest
  direct-entry frame the compiler emitted, which Cranelift reports after compilation.

A call site whose stack pointer has reached the floor takes the trampoline, which returns
to the entry's caller before it enters the callee. A body whose direct frame exceeds
`NATIVE_MAX_DIRECT_FRAME` (64 KiB) is never direct: the program compiles again without it.
A thread without room for the reserve below the entry, or whose bounds the platform does
not report, makes no direct call. So one entry's machine calls use at most the budget,
plus one direct frame, plus the deepest helper that frame calls, and never come nearer the
thread's low bound than the guard. Cranelift emits inline stack probes for every frame
larger than a guard page, so a large frame commits stack page by page instead of skipping
the guard. A program that recurses deeply with large frames therefore finishes as on the
VM on a small thread too, instead of overflowing the host stack. The stack query is
JIT-only: it serves compiled code, which Miri cannot run, and sits outside the Miri scope's
coverage gate with the rest of `native`. A call deeper than 256 direct calls
(`NATIVE_MACHINE_DEPTH`, the number of register windows) also takes the trampoline. Both
are representation guards ADR-0137 allows, never the declared limit. The direct call keeps
its callee's registers in one window buffer per compiled program, allocated at the
program's first entry into compiled code. A direct call reaches its callee by absolute
address, not as a near call: the JIT places each function's code wherever it allocates
memory, and in a process that has compiled many programs two functions of one program
can lie more than a near call's 2 GiB apart, which made Cranelift's relocation fail
during the integration's corpus run.
When a directly called body leaves compiled code, for a yield, a VM fallback, a trap, a
call request or an instruction whose helper needs the state's own register window, each
caller on the way out calls `stage_call`, which copies the windows into
`NativeCallFrame`s; the trampoline then gives every staged frame the permit its inline
admission counted (`admit_staged_calls`), outermost first, so the frames and permits are
the ones the trampoline would have built. An instruction that needs the state's window
hands its frame to the body's resumable entry at the same instruction (`STATUS_HANDOFF`)
instead of falling back to the VM, and a return the caller cannot take in registers does
the same. A direct result of a scalar or tree body carries a fixed tag, and a static tree
body's direct entry skips the arena check its caller already made.

**Spawns (H2).** A native `spawn` calls `start_task`, which reserves the child's root
permit in the child's own call depth, publishes the task handle and queues the task; the
VM registers queued tasks in spawn order before it acts on the chunk
(`register_started_tasks`). A refused root, at a zero allowance, starts nothing: the spawn
leaves compiled code and the VM's ordinary path refuses it before publication. A native
closure task's first chunk runs with the task's heap context active. That is defensive: a
closure-complete body is scalar, its direct callees keep trees in the arena, and no drop
inside a native first chunk is known, but if one exists it defers to the task's queue under
ADR-0018's per-turn budget, as it would on the VM. A first chunk that returns completes the
task without a VM frame, and
when its state holds nothing that can outlive the task, the next task of the same body
reuses it (`keep_closure_state`); any other first chunk gives the task its ordinary frame,
which takes that chunk's result at its next step. A finished native frame that owns
nothing returns without exporting its registers. A state makes its compact-task arena
only when it first publishes a task, keeps its tree view inline, and a call depth's
identity is a counter instead of an allocation.

**Yields (H3 and H4).** A yield keeps the native state on its frame
(`Vm::keep_native`), with its nested calls, permits and tree arena, and the next step
resumes it in place. A checkpoint that delivers a cancellation or a failed scope computes
its site from the innermost native frame (`current_site`), and `begin_unwind` exports a
resident state before any unwind, so the failure starts where it did before and the
unwind sees every frame; a yield whose task already has such a failure pending exports at
once. The arena handoff of the
[native-yield record](native-yield-2026-09-23.md) (`Frame.native_arena`,
`suspend_native`, `adopt_arena`) had no remaining caller and is removed: a suspended
continuation's arena now stays in its one state.

## Tests

The counts come from one counter mechanism, `wizc::native::transitions()`: per-thread
counts of call exits, spawn exits, VM fallbacks, region starts, closure starts (a child's
first chunk), exports, yields, and tree copies: trees copied from another arena into a
state's arena, with the fields copied. Arena storage is copied at exactly one place in the
tree, `TreeAggregate::import_tree`, where the count is taken. No code clones a whole arena:
`TreeStorage` has no `Clone`, and nothing copies its fields vector. Two other paths append
to an arena from outside it, `import_value` from a guest value and `import_packed` from a
packed aggregate; they convert values that left compiled code, the export and re-import
route that the region-start and export counts measure, and are not counted as copies. A
whole-arena clone written later would not be counted unless it counts itself.

| Test | Layer | What it shows |
| --- | --- | --- |
| `a_recursive_native_call_graph_makes_no_call_exits` | `crates/wizc/tests/memory.rs` | `alloc_churn`'s build-and-sum shape without a yield makes 0 call exits (818,800 per `alloc_churn` run at the base); an overflow deep in the recursion also makes 0 and matches the VM |
| `native_spawns_do_not_export_their_parent` | `crates/wizc/tests/concurrency.rs` | 100,000 native spawns make 0 spawn exits and 1 export, the parent's scope fallback; with one child dividing by zero, 0 spawn exits and 2 exports, and the VM's failure |
| `a_yielding_native_loop_keeps_one_state` | `crates/wizc/tests/memory.rs` | the `cow_unique` shape starts 1 region across its yields (127 at the base); an overflow after yields also starts 1 |
| `a_yield_inside_nested_native_calls_returns_without_fallback` | same | 20 rounds of build and sum, yielding inside the recursion, make 1 VM fallback, the final `print`; an overflow after yields makes 0 |
| `a_hot_native_loop_carries_only_what_it_uses` | `crates/wizc/src/native.rs` | in the generated IR of the `cow_unique` shape, no loop header carries a parameter that is the same on every back edge, the same constant on every edge, or unread in the loop. The test of the same name in `crates/wizc/tests/memory.rs` only checks that the program and an overflow in its hot loop match the VM, and passes at the base |
| `a_yielding_tree_loop_counts_one_region_and_no_arena_copies` | `crates/wizc/tests/memory.rs` | a native tree loop of 2,000,000 and of 4,000,000 links yields at least once per 4,000 links and still starts 1 region, exports once, at the fallback that prints, and copies 0 trees: one state keeps its arena across every yield, so the work stays linear in the links. Copying the held trees into a fresh arena at every entry, as a re-import on resume would, fails the test on its tree copies. A copy that bypassed the arena's import, such as a whole-arena clone, would not be counted; the import is the one path in the tree that copies arena storage (see the counters above). It replaces the native-yield record's wall-clock linearity test, which failed under load; wall-clock linearity belongs to the benchmark gate |
| `depth_refusal_at_the_exact_limit_inside_a_nested_direct_call` | `crates/wizc/tests/native_direct_calls.rs` | a recursion that reaches the limit exactly runs directly with 0 call exits; one call more is refused with the VM's `(limit 64, attempted 65)` after 1 call exit |
| `a_yield_inside_a_nested_direct_call_resumes_with_the_same_permits` | same | at a limit of 300, a 300-deep chain whose innermost loop yields finishes in 1 region, with no more call exits than yields; the chain one call deeper is refused after its yields |
| `a_fallback_inside_a_nested_direct_call_matches_the_vm` | same | the arena run makes 0 call exits; in the counted run, which turns the tree arena off, a call inside a nested direct chain falls back to the VM and the run matches it; so does an overflow after the fallback, which the VM raises |
| `a_trap_inside_a_nested_direct_call_matches_the_vm`, `a_panic_inside_a_nested_direct_call_matches_the_vm` | same | an overflow and a division by zero inside a 40-deep direct chain match the VM, with 0 call exits (the trampoline would make 40) and the caller's resource closed |
| `a_guest_panic_inside_a_nested_direct_call_matches_the_vm` | same | a guest `panic` raised by the native caller of a 40-deep direct chain as the chain returns, with 0 call exits and the caller's resource closed. A guest `panic` cannot run inside a direct call: a body that can panic is not a direct body, and a direct body calls only direct bodies |
| `cancellation_while_suspended_in_a_nested_direct_call_matches_the_vm` | same | a task suspended at a call entry inside its recursion is cancelled by a failing sibling as on the VM; every call exit is a suspension at a call entry when the quantum runs out (call exits equal yields), where the trampoline would make one per call |
| `cancellation_while_resident_at_a_yield_matches_the_vm` | same | a task resident at a loop yield inside a 20-deep direct chain, with 0 call exits, is cancelled by a failing sibling as on the VM |
| `a_summarized_return_through_a_direct_call_matches_the_vm` | same | a recursion whose last call is a guarded-return summary reaches the limit exactly with 0 call exits; one more is refused at the summarized call |
| `a_spawn_refused_at_zero_allowance_publishes_nothing` | same, and `crates/wizc/src/native/continuation/tests.rs` | a native spawning loop runs with no spawn exit and native first chunks at a limit of 1; at a zero allowance a close run for a refused host entry spawns natively, and the prepared child's root is refused at attempted depth 1 before publication, as on the VM |
| `deep_direct_recursion_with_large_frames_matches_the_vm`, `deep_direct_recursion_with_192_kib_left_matches_the_vm`, `native_main_thread` | `crates/wizc/tests/native_direct_calls.rs` and `crates/wizc/tests/native_main_thread.rs` | a recursion 600 deep with 1,000 values live across each call finishes as on the VM on a fresh 1 MiB thread (the budget term binds), on a 1 MiB thread with only 192 KiB of stack left when the program starts (the thread term binds; the compile runs first, because the debug build's front end needs more than 192 KiB), and on the process's main thread: `crates/wizc/tests/native_main_thread.rs` is a test target without a harness (`harness = false`), so its own `main` runs on the main thread, which Rust names `main`; it compiles the program there, leaves 192 KiB of the main thread's stack by recursing into padded frames, and runs it natively, and exits nonzero when the output differs from the VM's. Cargo builds and runs it under `cargo test` like any test target, so it needs no other build artifact. All three run one fixture and require that `deep` is entered natively and makes more call exits than the 256 register windows alone allow (at most 3 for 600 calls), so the stack floor routed calls to the trampoline (the main-thread target's two checks were added on 2026-10-01). With 10 values live, 150 deep on the fresh thread, every call stays direct; that run would fail if the thread's stack bound went unreported, since no call is direct then. The main-thread target has no such run, and since 2026-10-03 it also requires fewer exits than its 600 calls, so some of its calls were direct. At `01a246b`, which bounded machine calls only by count, the program overflows the 1 MiB thread's stack; at `eabd06d`, whose floor ignored the thread's bounds, the 192 KiB-left test overflows. The unit tests `the_direct_stack_floor_keeps_the_budget_and_the_thread_reserve`, `a_direct_frame_over_the_bound_leaves_its_body_indirect` (in `crates/wizc/src/native.rs`), `a_thread_stack_low_bound_lies_below_its_live_frames_at_least_its_size_away` and `an_address_outside_the_thread_stack_has_no_known_bound` (in `crates/wizc/src/native/stack.rs`) check the floor, the frame bound and the stack query |
| `helpers_called_at_the_stack_floor_fit_in_the_reserve` | `crates/wizc/src/native/continuation/tests.rs` | in the debug build, a recursive build and sum (tree construction, field projection, variant tests, releases) and a 297-deep chain that yields in its innermost loop (`stage_call`) start ever closer to the thread's low bound plus the reserve, 2 KiB at a time, until their direct calls stop; the last run with direct calls made them down to the floor and called each helper there, and every run matches the VM. Rerun with the reserve's guard and headroom changed (controls `c7-*` in the evidence), in the debug build on Windows, where the lowest 28 KiB above the reported bound is unusable: guard 32 KiB with headroom 0 and 0 with 32 overflow; 32 with 16 and 32 with 32 pass. So the helpers at the floor need more than 4 KiB and at most 20 KiB, and the 64 KiB headroom holds them with room to spare |
| `a_parent_that_fails_after_native_spawns_cancels_its_queued_children` | `crates/wizc/tests/concurrency.rs` | a parent that divides by zero, or is refused a call at a limit of 8, in the chunk that spawned 10 native children fails as on the VM, with no spawn exit, no yield and no child first chunk, so the failure falls in the chunk that queued them; the queued children are registered and cancelled with the scope, and the scheduler's own assertions check that each root permit is retired once |
| `a_resource_limit_in_a_childs_first_chunk_matches_the_vm` | same | a child whose native first chunk recurses 11 deep finishes; one that recurses 41 deep at a limit of 16 is refused in its first chunk, before it has a VM frame, as on the VM |
| `a_childs_first_chunk_drops_within_the_deferred_budget` | same | eight children whose native first chunks call bodies that build and drop depth-12 trees, and the same with one child dividing by zero, keep every deferred-drop batch within 256 values with nothing drained unbudgeted, on the VM and natively with counters. The drops happen where the counted runs leave compiled code, so the test checks the budget, not that a native first chunk drops anything; it passes at the base too |
| `tearing_down_a_vm_with_a_resident_task_releases_its_state` | `crates/wizc/tests/memory.rs` | a host that panics at a scheduling event drops the machine while a child is resident at a loop yield, with and without a direct chain in flight; nothing is left live or deferred, and the next run on the thread matches the VM |
| `tearing_down_a_vm_with_a_resident_task_retires_its_deep_value_through_bounded_turns` | same | the same stop while the resident child holds a 2,000-deep chain, so teardown retires it through synthetic turns under the per-turn bound of [ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md): the test requires that teardown deferred and drained values, that no batch exceeded 256 and that nothing drained unbudgeted. Measured on 2026-10-01 at `ff3358c` by a probe that repeats the test's stopped run and prints its counters (`s0-teardown-measurement`, retained with the round-3 task records), three runs alike: 12 turns, the largest 256 values, 2,977 values in all. With teardown's drain unbudgeted in an isolated copy (control `s0-teardown-unbudgeted`, retained with the round-3 task records), the test fails on its batch bound: one turn of 2,977 |
| `stage_call_refuses_a_window_outside_the_direct_call_windows` | `crates/wizc/src/native/continuation/tests.rs` | a window inside the entry's direct-call windows stages the call and admits its one permit; a window outside them fails the chunk before any permit is taken or any frame changes |
| `a_cell_register_keeps_its_cell_across_a_native_region`, `direct_calls_reach_their_callees_at_any_distance` | `crates/wizc/src/native/continuation/tests.rs`, `crates/wizc/src/native.rs` | a callback's update to a captured `Int` reaches the VM through a native region that carries the variable's cell, as on the VM (the corpus program `run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-02.wzi` printed `0` for `2` before); every native entry of `main` lies after its call to `run`, and the native run starts one region (both required since 2026-10-01) and exports one state to a VM frame (required since 2026-10-03), which only `main`'s region does here, because `first`'s region returns owning nothing and `run` and the callback have no entry, so compiled code resumed `main` after the callback; and no generated function calls anything as a near function. Both fail without their fixes |

Each control runs natively, natively with memory counters, and on the VM, and all three
agree; each first checks that native code enters its recursive functions, and asserts the
transitions its name claims. The existing
suites run unchanged: the differential, oracle, call-depth, concurrency and memory tests,
and `every_memory_workload_agrees_natively_and_on_the_vm`. Two unit tests changed with the
behavior they encoded. `native_traps_export_current_register_ownership` now expects the
trap's destination and scalar operand registers to export as uninitialized, since a trap
publishes only registers that may own a value. The arena-adoption test is now
`a_resident_continuation_keeps_tree_handles_and_a_fresh_one_refuses_before_mutation`: a
yielded state resumes in place with its tree storage, and the same continuation exported
and resumed in a fresh state still exits to the VM before any mutation.

## Measurements

**The memory gate.** The integrator ran `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate`
on 2026-09-27 at 14:43Z from a clean copy of `eabd06d`, on a quiet machine (no cargo or
rustc process, WSL idle, affinity `0x4`). It exited 0 with every row under 1.5x of Go:
`alloc_churn` 0.942, `cow_unique` 1.202, `cow_shared` 0.408, `green_fanout` 0.810,
`deep_drop` 0.160, `frame_reuse` 1.386 and `list_map_churn` 0.952. The integration head
`f1682fd`, without this change, failed four rows in the same session. The record is
[gate-2026-09-27.json](../../benchmarks/memory/gate-2026-09-27.json), entered in [the
benchmark record](../../benchmarks/memory/RESULTS.md); the session's logs and runner
hashes are in the round-2 task record's `b1-measurements/quiet-gates-2026-09-27/`. A quiet
interleaved wall-clock run in the same session put `eabd06d` at `12e1564`'s cost on every
row except `green_fanout`, 15% above. The run predates the stack-bounds fix, which adds
work at each entry and each direct call, so the final tree owes one more quiet gate run.

**Cycle batches.** Cycle counts are the minimum of each invocation's runs, from `scripts/cycles.py` of the
round-2 task record, pinned to one P-core with five interleaved rounds, the three runners
rotating within each row. They are robust to preemption but not to a busy sibling
hyperthread; they compare builds, they do not decide the gate. The runners are `12e1564`
and `b18b45c`, set to the default quantum of 4,000, and this change at `7418c16`. The
machine was 4 to 18% busy with no build running. Medians in millions of cycles, with the
range of invocation minima:

| Row | `12e1564` | `b18b45c` | this change |
| --- | --- | --- | --- |
| `alloc_churn` | 7.40 [7.24, 7.43] | 159.7 [158.6, 161.4] | 7.72 [7.47, 7.80] |
| `cow_unique` | 1.635 [1.616, 1.654] | 2.796 [2.787, 2.839] | 1.540 [1.521, 1.545] |
| `cow_shared` | 5.25 [5.11, 5.27] | 5.31 [5.22, 5.41] | 5.23 [5.13, 5.40] |
| `green_fanout` | 166.0 [162.2, 167.2] | 717.1 [711.2, 741.5] | 186.6 [185.4, 190.3] |
| `deep_drop` | 12.92 [12.88, 12.96] | 13.40 [13.35, 13.45] | 10.37 [10.35, 10.45] |
| `frame_reuse` | 35.3 [35.2, 35.8] | 34.5 [34.1, 34.6] | 33.4 [33.1, 33.9] |
| `list_map_churn` | 8.74 [8.65, 8.82] | 8.86 [8.81, 9.05] | 6.37 [6.14, 6.48] |

Every program's output is the same on the three runners. Two rows stay above `12e1564`,
outside its range: `green_fanout` by 12% and `alloc_churn` by 4%. The earlier batches at
`ecdcbef`, before the child heap context and the stack floor, already put `green_fanout`
8% above. `cow_unique`, `deep_drop`, `frame_reuse` and `list_map_churn` are faster than
`12e1564`. Against the 2026-09-02 ratios a 12% gap on `green_fanout` (1.260 there) stays
under the gate's 1.5x, as the quiet gate above confirms.

**The first chunk's heap context, by ablation.** One batch at `6fd6595` ran the final tree
beside an ablation runner that is the same tree without the heap context in a child's
first chunk (`ablation_first_chunk_context.py` in the evidence), with `12e1564` and
`b18b45c`. The machine was 24 to 51% busy with three to seven builds running, so only
large differences resolve:

| Row | `12e1564` | this change | ablation |
| --- | --- | --- | --- |
| `alloc_churn` | 7.30 [7.23, 7.46] | 7.67 [7.61, 12.18] | 7.77 [7.68, 8.19] |
| `green_fanout` | 178.3 [171.7, 189.5] | 201.2 [189.8, 222.7] | 197.9 [183.9, 224.3] |

The heap context costs `green_fanout` 1.7% at the medians, well inside both ranges: too
little to resolve here. A 4% difference, which an earlier comparison of batches taken
under different loads attributed to it, lies inside both ranges too, so the batch
resolves neither figure. The other five rows differ by no more than 2%
between the two runners. The context stays, as a defensive measure. The gaps against
`12e1564` are a follow-on item (see What remains).

## What remains

On 2026-10-01, the first two items below are done: the quiet, pinned gate on the final tree
ran on 2026-09-28 at `bd730d6` and holds every row (the 2026-09-28 entry of [the benchmark
record](../../benchmarks/memory/RESULTS.md)), and [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)'s
ownership note of 2026-09-27 names the resident state as the arena's one holder.

- One more quiet, pinned gate run, `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate`,
  on the final tree with the stack-bounds fix, recorded in [the benchmark
  record](../../benchmarks/memory/RESULTS.md).
- [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)'s
  ownership note of 2026-09-26 describes the arena handoff this change removes; the
  invariant it states, one holder per arena, still holds, now with the resident state as
  that holder. The note is the owner's to update.
- Direct bodies still exclude `Borrow`, so a function that passes one of its parameters
  unchanged to a call is not a direct body and its calls take the trampoline.
- A follow-on item: `green_fanout` runs 12% to 15% and `alloc_churn` 4% above `12e1564`
  in the quiet cycle batch and the quiet interleaved wall-clock run. About 8% of the
  `green_fanout` gap was already there at `ecdcbef`, per-child cost the spawn repair
  leaves; the first chunk's heap context is not a resolvable part of it (the ablation
  above), and the rest is not yet traced. This change is judged by the quiet memory gate,
  where both rows stay under 1.5x of Go; closing them against `12e1564` is separate work.
- Compile memory grows quadratically with a function's locals (review 2, pre-existing): a
  follow-on for the integrator, outside this change.

## Resident arena reclamation, 2026-10-07

Safe-point reclamation is `implemented` under ADR-0107's ownership notes. Before the VM
resumes a resident native continuation, `NativeState::reclaim_tree_arena` synchronizes
compiled appends and checks the arena's owners. A nonempty arena is cleared only when
its storage has one `Rc` holder and neither an owned nor a borrowed tree remains in the
current registers, any outer or staged call frame, the staged active window, or the
pending result. An exported aggregate keeps another storage holder and prevents the
clear. Retired register-pool windows are not live owners. Empty storage skips the scan.
The clear retains capacity, refreshes the compiled view and records the arena reset and
reclaimed field counts; it changes no guest heap count, call permit or scheduler fuel.

The host-built continuation tests exercise each live carrier, an exported aggregate,
empty storage, initialized compiled appends not yet reflected in the vector length,
capacity and view preservation, repeated reuse, and retired-window exclusion. These
tests run without compiling native code and remain eligible for the existing Miri scope;
no nightly job was run for this change.

VM/native agreement is `tested` by
`a_suspended_continuation_reclaims_its_arena_at_a_safe_point` in
`crates/wizc/tests/memory.rs`. Both fixtures build short-lived trees in sixteen rounds,
each followed by a long scalar stretch. The first prints `322168`; the second overflows
after all rounds and propagates the same panic and cleanup on both backends. Counted
native execution agrees as well and retires every admitted heap allocation. Each run
must reset at least eight times and reclaim at least three quarters of the 6,176 fields
the trees append: per round, 129 two-field nodes and 128 one-field optional wrappers.
The existing two-million and four-million-link yielding chains require zero arena resets
while their tree remains live across every yield.

The [untimed transition packet](artifacts/native-continuation-arenas-2026-10-07/README.md)
compares all seven memory workloads and three fixtures at `b9705bd` and `df6df2c`.
All VM, native and counted-native observations agree; the nine existing transition
counters and counted guest counters are unchanged. Each new fixture resets sixteen
times and clears 6,176 fields. Allocation churn clears 494,109 fields in one reset;
the live-tree fixture and other six workloads reset zero times. Counted execution
disables the compact tree representation, so its guest counters establish cleanup
agreement rather than arena reclamation. The base's two new-counter placeholders are
explicitly unavailable, not measured zeros.

An isolated archive of `df6df2c` passes the selected integration test before mutation.
Removing only the resume-point reclamation call rebuilds the library and test executable
and fails at the reset-count assertion, with zero resets. The packet retains the exact
mutation, source and executable identities, failure location and raw-log hashes, and
states the measured candidate's nonverbose build-log limit. Clearing retains buffer
capacity for reuse; field counts do not measure bytes returned to the operating system.
The earlier timed performance records are unchanged. This evidence adds no timing gate
or G-026 declaration. ADR-0107's dated undelivered-status sentence is reserved for the
owner's update after acceptance.

## Exact direct-call transition counters, 2026-10-10

The trap and division controls are `tested` with complete native transition counts in
both arena and counted execution. Their former one-region assertions described the
earlier regional split. At integration base `48afbca2`, the successful companions passed
VM/native output and failure agreement, cleanup output, and zero call exits before
failing that count. The two-file consumer correction changes no production code or
fixture. The [native direct-call controls](../../crates/wizc/tests/native_direct_calls.rs)
now assert every transition field in both native modes:

| Fixture | Region starts | VM fallbacks | Exports | Every other transition field |
| --- | --- | --- | --- | --- |
| `scaled`, trap `-01` | 2 | 2 | 2 | 0 |
| `scaled`, trap `-02` | 2 | 1 | 2 | 0 |
| `ratio`, division `-01` | 2 | 2 | 2 | 0 |
| `ratio`, division `-02` | 2 | 1 | 2 | 0 |

The two successful fixtures still print `175\nclosed held\n` and
`60\nclosed held\n`, respectively, without failure. Each abnormal companion prints
`closed held\n` and retains its existing typed failure prefix: Int overflow in `*`, or
division by zero. The helper still checks direct entry for `scaled` or `ratio` and
compares the complete output and rendered failure on the VM, arena-native, and
counted-native backends. Zero call exits remains an exact assertion through the full
counter equality.

Source-free debugger observations of each successful fixture recorded body 2 entering
at PC 4 and exporting a VM fallback at PC 27, then body 0 entering and exporting a VM
fallback at PC 3. The actual recursive function was body 1 with native entry at PC 0;
no separate imported state for it was recorded. This identifies the extra start as
body 0, rather than another caller state. Body 0's name, opcode, source span and value
tags were not read, so identifying it as resource cleanup or assigning a flat-Borrow
cause remains inferred. These are state checkpoint PCs, not observations of every
executed instruction. The earlier retained-Linear caller-entry hypothesis is displaced
by the actual body identities. The abnormal observations captured complete counter
structs and existing result locals; they did not trace their body/PC imports.

Both exact test functions then reached their previously unexecuted `-02` companions,
passed backend agreement and semantic assertions, and failed only the unchanged
one-region expectation with two observed starts. Those failures and the observer's
earlier pointer-layout refusal remain retained separately. The corrected complete
assertions passed both exact functions, followed by all 12 controls in the unchanged
`native_direct_calls` target. The source-bound receipts are under
`build/overseer-m1-20261009/reports/native-direct-consumer-final-48afbca2`; the debugger
receipts and abnormal disposition are under
`build/overseer-m1-20261009/reports/native-direct-consumer-observer-amended-48afbca2`.
The debugger retained Rust result representations without reading string pointers;
exact stdout and failure prefixes are established by the unchanged passing assertions,
not an independent copy of every rendered failure byte. This finite agreement evidence
adds no timing, memory, general native completeness, scale, nightly or declaration
qualification. Historical measurements above remain unchanged; final combined checks
are separate.
