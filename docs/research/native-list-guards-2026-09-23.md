# Native list guards run on every entry into their loop

This record documents a memory-safety defect in the native tier's list accesses and its
repair in `fbe9a73`. From `cd619af` through `1458d1c`, a hoisted list guard ran only when
native execution was dispatched at one instruction of the loop it protected, while the
accesses it licensed skipped their checks on every path, so native code wrote past the end
of a list, or into a list another binding shared, where the VM traps or copies. The guard
now belongs to the access's loop region and runs on every entry into it. Since 2026-10-03 a
guard accepts a shared list that native code built or imported while it was unique, a guarded
write checks its owner's tag, and a failed guard keeps its region on the VM for the rest of
the activation
([the section of that date](#shared-lists-the-per-write-check-and-refusal-2026-10-03)).

- Date: 2026-09-23, revised 2026-10-03 and 2026-10-04
- Lifecycle: implementation record
- Change: `fbe9a73` (the repair and its tests), `91e6592` (two of those tests extended
  to the programs existing tests run) and `4d3eb1b` (a test for the call-continuation
  shape), on `lane/list-guards` from `1458d1c` (`lane/native-sign`); `e99d931` (the
  2026-10-03 change and its tests) and `5246ff0` (a direct test of the per-write check), on
  `lane/runtime-tcb` from `ff3358c`
- Evidence classes: `tested` unless a paragraph says otherwise

## What a list guard licenses

The native tier (the Cranelift lowering in `crates/wizc/src/native.rs`) checks three things
before an integer list read or write: that the owner register holds an integer list,
uniquely owned for a write; that the index is an `Int`; and that the index is inside the
list. When the sign analysis proves an upper bound `h` for the index and nothing in the
loop can change the list, the lowering hoists those checks into one *list guard*: the owner
is a uniquely owned integer list with at least `h + 1` elements. A failed guard exits to
the VM, which runs the same instructions with their checks. The access itself then reads
or writes through the list's data pointer with no check at all (`emit_int_list_read` and
`emit_int_list_write` with a guarded owner). That is sound only if, on every path to the
access, the guard has run after the last instruction that could change the owner.
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
requires that proof: absence of proof disables the optimization.

On 2026-10-03 the guard stopped requiring a uniquely owned list: it licenses the bounds,
and a guarded write checks on its own whether the list is shared
([the section of that date](#shared-lists-the-per-write-check-and-refusal-2026-10-03)).

## The defect

`native_list_guards` hung each guard on one instruction, the highest-numbered native entry
(a cycle entry, a native call or its continuation) sharing a cycle with the access, and
`compile_body` emitted it only in that instruction's resume block. A resume block runs only when native execution is dispatched at that
instruction; native jumps and fall-through go to the ordinary block. Four shapes therefore
reach an unchecked access with no guard:

- **A second loop entry.** In these programs the lowering places an `if`'s false arm after
  the body's `Return` and jumps back from it into the loop, and `native_cycle_entries`
  marks the jump's target as a second entry. The guard sat on that later entry; the VM
  enters native code at the loop header.
- **An outer loop.** The VM enters at the outer loop's header and native code falls into
  the inner loop, whose guard hung on another instruction.
- **A preceding loop.** Native code finishes one loop and falls through into the next.
  This is the shape of `benchmarks/memory/cow_unique.wzi`: its write loop's guard never ran,
  and the list only happened to be long enough and unique.
- **A call continuation.** A native call to a function leaves native code, and execution
  resumes by dispatch at the call's continuation, which ran no guard when the guard sat on
  another entry. In `ys = same(xs); xs[i % 8] = i; t = bump(t)` inside `for i in 0..100`,
  where `same` returns its argument, the returned `ys` shares `xs`'s buffer, so the VM
  copies `xs` before the write; the base's unchecked write landed in the shared buffer
  instead. This shape corrupts values, not the heap: the VM prints `ys[3]`, `xs[3]` and
  `t` as `91 99 100`, the base's native tier `99 99 100`, with no crash.

An independent review of `lane/native-sign` on 2026-09-23 reported the first shape as
blocking; the next two came out of this repair, and an independent review of the repair
found the fourth. The placement is as old as the guards: `git log -S` on
`fn native_list_guards`, on `emit_int_list_guard` and on `fn native_cycle_entries` names
`cd619af` (2026-08-29, "Complete the pre-package language foundation"), whose parent
`2b79c75` has no native tier at all (no `crates/wizc/src/native.rs`; `cd619af` adds it),
and `cd619af`'s placement code is the same as at `1458d1c`. That attribution is from
source, not from a build of `cd619af`; the review reproduced the defect on two builds from
before the sign analysis. At `cd619af` the index bound came only from remainders
(`nonnegative_remainder_bound`); the sign analysis (`0cda39c`) bounds sums and products
too, so more accesses went through the same placement.

## Reproductions

The review's three programs each write a local list inside `for i in 0..100`, behind a
branch that re-enters the loop: a two-element list written at `i % 8`; an eight-element
list, shared with `let ys = xs`, written in bounds at `i % 8`; and a two-element list
written at `a + b` with `a = i % 4` and `b = i % 3`. Each has a single-entry counterpart
without the branch, and two more programs cover the other shapes: a two-element list
written at `i % 8` in an inner loop, and in a loop that follows the loop that built it.
The VM traps with `index 2 is out of bounds (length 2)` on all of them except the shared
list, which it copies before the first write, so both versions print `ys[0]`, `xs[0]` and
`ys[7]` as `1 5 8`.

At `1458d1c`, scratch versions of these programs (the branch's counter named `t`, and
incremented on every iteration in the single-entry versions), run through the debug
`memory_bench` example, ended in `0xC0000374` (heap corruption), `0xC0000005` (access
violation, for the shared list) or `0xC0000409` (an abort after `misaligned pointer
dereference: address must be a multiple of 0x8 but is 0x5`: a written element later read
as a pointer) for every program with a second loop entry, the inner loop and the following
loop; which one varied between runs. The single-entry versions trapped or printed as the
VM does. With the change, every program traps as the VM does or prints the VM's output.
The programs, both builds' outputs and the runner are retained with the round's task
records, in `list-guards/reproduction/`, outside the repository. The repair's review ran
the call-continuation program the same way: `99 99 100` on the base's build, `91 99 100`
on the change's, as on the VM; its program and outputs are retained with that review.

## The rule

A *loop region* is a strongly connected component of the body's control-flow graph with
more than one instruction (`loop_regions`, Tarjan's algorithm). An access skips its checks
only when all of these hold (`native_list_guards`):

1. native code runs the access;
2. the access lies in a loop region;
3. the sign analysis bounds its index;
4. a read's borrow of the owner lies in the same region;
5. no native instruction in the region names the owner, except a borrow of it, a place
   check, or a store of one element through a list index (`invalidates_list_root`, where
   an instruction names every register in its kill set or among the registers its native
   lowering touches).

The region then owns one guard per owner, at the largest length its accesses need. The
region's guards run at every resume point inside it (a dispatch into native code: a VM
entry, a call continuation, or a jump's resumption after a yield) and on every native edge
that enters it from outside (`guarded_loop_entries`). Each such instruction gets an entry
block that runs the guards and continues to its code; a jump or fall-through from outside
the region lands there (`Targets`), while an edge inside the region does not, so a loop pays
for its guards once per entry, not per iteration. A failed guard exits to the VM at the
entry instruction.

Why this is sound (`argued`): a native path into an unchecked access began at a resume
point. Consider its last entry into the access's region. That entry was either a dispatch
at a resume point inside the region or a native edge from outside it, and both run the
region's guards. After it, the path stays in the region, where no native instruction
changes the owner, so the guard's facts still hold at the access. An instruction native
code does not run exits to the VM before it executes, and native code comes back only
through a resume point, which rechecks. The tests below check this argument by searching
every native path.

Why not refuse instead: refusing an access when more than one native entry shares a cycle
with it closes the second-entry shape, and the inner-loop shape at the cost of its elision
(in the inner-loop program the outer header, the inner header and the outer loop's landing
after the inner loop all share a cycle with the access), but not the preceding-loop shape:
that write loop has one cycle entry, and native code reaches it from the loop before by
fall-through. Refusing whenever another resume point can reach the access closes all four
but removes `cow_unique`'s three unchecked accesses, because its build loop's resume point
flows into the write loop, and that workload is a row of the memory gate. Guarding every
entry keeps every elision the base made (see the corpus comparison below).

The owner test also changed. The base listed the instructions that end a guard and missed
writes that name the owner as their destination, a `Store` of the owner into another
binding, and a copied closure capture. It now starts from the kill set, so any instruction
that names the owner ends the guard unless it is one of the three kept forms.

## Evidence

### Tests

`crates/wizc/src/native/list_guard_tests.rs` compiles each program, requires
`require_native_hot_paths`, runs `main` with `Vm::new` and `Vm::new_native`, and asserts
equal output and, for a trap, the same message, cause, module and span:

| Test | Program | Outcome on both tiers |
| --- | --- | --- |
| `a_short_list_written_past_its_end_behind_a_second_loop_entry_traps_like_the_vm` | two elements, `i % 8`, branch | `index 2 is out of bounds (length 2)` |
| `a_short_list_written_past_its_end_in_a_single_entry_loop_traps_like_the_vm` | the same without the branch | the same trap |
| `a_shared_list_written_behind_a_second_loop_entry_is_copied_like_the_vm` | shared eight elements, branch | `1 5 8 0` |
| `a_shared_list_written_in_a_single_entry_loop_is_copied_like_the_vm` | the same without the branch | `1 5 8` |
| `a_summed_index_written_behind_a_second_loop_entry_traps_like_the_vm` | `xs[a + b]`, branch | the same trap |
| `a_summed_index_written_in_a_single_entry_loop_traps_like_the_vm` | the same without the branch | the same trap |
| `an_inner_loop_entered_from_its_outer_loop_traps_like_the_vm` | the inner-loop shape | the same trap |
| `a_loop_entered_from_the_loop_before_it_traps_like_the_vm` | the preceding-loop shape | the same trap |
| `a_list_shared_by_a_call_result_is_copied_after_the_call_like_the_vm` | the call-continuation shape | `91 99 100` |
| `guarded_accesses_agree_with_the_vm_across_yields_and_both_loop_entries` | eight elements built by a loop, then 20,000 guarded reads and writes behind a branch, yielding at the VM's 4,000-step fuel quantum | `9546189 2858 2859`, computed independently |

The last test is the success path: its guard passes, so the unchecked accesses run, across
both loop entries and every resumption after a yield. The failing guards in the others are
the abnormal exit. In `crates/wizc/src/native.rs`'s test module:

- `loops_keep_their_unchecked_list_accesses`: in the four programs whose loops existing
  tests run with unchecked list accesses, which the corpus comparison below identifies
  (`cow_unique` and the `vm` fixtures `native_regions_mutate_unique_integer_lists_with_exact_counters-01`,
  `native_regions_preserve_scheduler_turns_across_vm_exits-01` and
  `native_scalar_regions_cross_generic_vm_boundaries-01`), and in the ten programs above,
  every native list access inside a loop of the program's own functions still skips its
  checks, and `cow_unique` keeps exactly three unchecked accesses under one guard (owner
  register 0, length 4,096).
- `every_native_path_to_an_unchecked_access_runs_its_guard`: for every body of the ten
  programs, the three `vm` fixtures, the seven memory workloads and `examples/v0.1`, a
  search over (instruction, guard holds) states from every resume point, following native
  edges within the body, running the entry guards and clearing the flag at any instruction
  that invalidates the owner, never reaches an unchecked access with the flag clear. It
  covers exactly 20 unchecked accesses: 12 in the ten programs, 3 in `cow_unique` and 5 in
  the fixtures. The search reuses the regions, entries and owner test it checks, so it
  checks the placement argument, not the owner test; the agreement tests check behavior.
  Only the call-continuation program exercises a guard at a call continuation: with call
  and spawn continuations dropped from `guarded_loop_entries` in an isolated copy, no test
  failed at `3bb9554`, while at `4d3eb1b` this search (at the write, pc 40 of `main`) and
  the call-continuation agreement test fail. That mutation check is retained with the
  round's task records in `list-guards/mutation-continuation-4d3eb1b/`.
- `only_borrows_place_checks_and_element_stores_keep_a_list_guard`: the owner test on 24
  instructions, including a write to the owner as destination, a copy by `Dup`, `Load`,
  `Store` and a closure capture, a call that consumes it, and an element store whose index
  or value is the owner.
- `loop_regions_are_the_strongly_connected_components`: nested loops with a second entry
  form one region, a following loop another, and straight-line instructions their own.

### Negative control

The control ran twice, each time in an isolated copy of the tree (a `git archive` extract
under the worktree's ignored `target/`, not a worktree) with `crates/wizc/src/native.rs`
replaced by the base's and only the `mod list_guard_tests;` declaration added: at `fbe9a73`
with the first nine tests, and at `4d3eb1b` with all ten. Each test ran alone with `cargo
test -p wizc --lib --locked native::list_guard_tests::<name> -- --exact`:

| Test | Base placement, tests of `fbe9a73` | Base placement, tests of `4d3eb1b` |
| --- | --- | --- |
| short list, second entry | process exit `0xc0000374`, `STATUS_HEAP_CORRUPTION` | abort `0xc0000409` after `misaligned pointer dereference` |
| short list, single entry | passed | passed |
| shared list, second entry | process exit `0xc0000005`, `STATUS_ACCESS_VIOLATION` | the same |
| shared list, single entry | passed | passed |
| summed index, second entry | process exit `0xc0000374`, `STATUS_HEAP_CORRUPTION` | the same |
| summed index, single entry | passed | passed |
| inner loop | process exit `0xc0000374`, `STATUS_HEAP_CORRUPTION` | failed: native printed `5 3` where the VM traps |
| preceding loop | process exit `0xc0000374`, `STATUS_HEAP_CORRUPTION` | the same |
| call continuation | not yet written | failed: native printed `99 99 100`, the VM `91 99 100` |
| guarded accesses across yields | passed: the list is long enough and unique, so the missing guard was harmless | passed |

How a run past a list's end fails varies between runs; every shape with a missing guard
failed in both. The scripts and outputs are retained with the round's task records in
`list-guards/negative-control/` and `list-guards/negative-control-4d3eb1b/`. Every copy
builds its test binary under one name in the shared target directory, and the corpus probe
below later rebuilt the first copy in place, so the first control's binary is gone; the
second control's binary is kept in the lane's scratch, with its SHA-256 recorded beside
its logs.

### Corpus comparison

A one-off probe, not committed, compiled every `.wzi` file with a `main` under
`benchmarks`, `crates/wizc/tests`, `docs/research/artifacts`, `evals`, `examples` and
`generated` (866 files) with the base's `native.rs` and with the change's. 494 compile
natively under both; 370 have checker errors or fail VM compilation, and 2 fail native
compilation identically under both. For each body the probe listed the unchecked accesses
and searched native paths from every resume point for one reached before any guard for its
owner ran:

| | Unchecked accesses | Reached with no guard run |
| --- | ---: | ---: |
| base `1458d1c` | 8, in 4 bodies | 7: `cow_unique` (3), `native_regions_mutate_unique_integer_lists_with_exact_counters-01` (3), `native_scalar_regions_cross_generic_vm_boundaries-01` (1) |
| `fbe9a73` | 10, in 5 bodies | 0 |

Every access the base left unchecked is still unchecked. The two new ones are `costs[0]`,
read and written in the outer loop of `generated/problems/edit_distance.wzi`. The base
skipped them because no native entry shares a cycle with them: every cycle of that loop
passes a builtin call the VM runs (`target.len()`, the inner range's limit). With the
change their region's guard would run at the loop's native resume points and on the native
edge into it, but neither access ever runs natively, as the repair's review found from a
`WIZZY_BENCH_DUMP` of the change's build: the outer loop's region has no native resume
point, native code enters `min_distance` only at its first loop and leaves it at
`source.len()` before the edge into the region, and after a yield the VM re-enters native
code only at an entry. The five programs with unchecked accesses print the same output on
the VM and natively with the change, `cow_unique` its full `5087153028224`; for
`edit_distance` that agreement says nothing about its two new accesses. The review found no
committed program with a native call inside a guarded region, so this corpus does not
exercise the call-continuation shape. The probe, its outputs and the comparison are
retained with the round's task records in `list-guards/probe/`.

### Gate record

At `fbe9a73`, on Windows with the `1.97.1` toolchain: `cargo fmt --all -- --check`,
`cargo clippy --all-targets --locked -- -D warnings`, the same with `--features
stack-profile`, `cargo test -p wizc --lib native::` (109 passed), `cargo test -p wizc
--test law --test docs --test links` (11, 14 and 2 passed), `node
scripts/generate_agent_reference.mjs --check`, and the trusted change-contract check
(`within-declared-paths`, nothing out of scope) all exited 0. A first `cargo test
--workspace --locked` at that commit never reached a test: `rustc` failed to start for two
integration test binaries (`0xc0000142`, `STATUS_DLL_INIT_FAILED`) during a disk-space
emergency on the shared machine, and the site check exited 1 without running: the
command that links `site/node_modules` failed under Git Bash's path conversion (`Invalid
switch`). Both failures are superseded. The gates at the lane's final head, which adds this
record, including the workspace suite and the site check, belong to the lane's handoff in
the round's task records: a record cannot quote the checks of the commit that contains
it.

## Shared lists, the per-write check and refusal (2026-10-03)

On 2026-10-03 a list guard stopped promising that its list is unique. A guard now accepts an
integer list that another binding shares, if the list is in native code's own
representation; a list that was already shared when native code first imported it still
fails the guard ([What a guard licenses now](#what-a-guard-licenses-now)). A guarded write
checks its owner's tag before it writes in place, every helper that can make a list shared
also refreshes the other registers that may hold the list, and a failed guard keeps its loop
region on the VM for the rest of the activation. These are items B4 and B5 of the native
tier's open evidence for G-026. Evidence classes are `tested` unless a paragraph says
otherwise.

### A tag cached across a copy

Compiled code keeps each register's representation tag (an integer list, unique or shared,
or a borrowed view of one) in a machine value and trusts it at the register's next use. A
helper that can change whether a list is shared, `clone_object`, `list_write`, `list_push` or
`map_write`, retags every register in the state's memory that points at the list
(`retag_specialized`), but compiled code read back only the helper's operands, so any other
live register that held the same list kept the tag it had cached. That happens in two shapes:

- A borrow live across a copy of its owner, which source produces. In
  `total += xs[xs.len() - 1 - i % 8]`, the borrow of `xs` that feeds the read is live while
  `len` takes a copy of `xs`, and the copy makes the list shared. When compiled code then
  leaves for the VM at `len`, the export finds the borrow still tagged as a view of a unique
  list beside its owner's shared tag, and stops the host with "every native borrowed
  register retains its exact owner".
- A copy of a borrow, which leaves the owner tagged unique, so that a write through the
  owner lands in place in the list the copy shares. A scan of 655 corpus programs at
  `ff3358c`, which follows each borrow forward in program order and lists the instructions
  that read it, finds no copy of one (retained with the round-3 task records), so a body built
  by hand tests this shape.

Each of those helpers now also publishes before the call, and reloads after it, every live
register that can hold the same object (`object_aliases`): the parameters, which a caller may
pass as borrows of one owner, and the destination and the owner of every borrow
(`aliasable_registers`). That set is complete for the code the compiler emits today
(`argued`, not tested). A borrow comes only from the memory pass's two rewrites of a `Load`
(`crates/wizc/src/vm/memory.rs`), for the one read that consumes it or for a call's argument.
A call seats its arguments in its window only after every given argument has been evaluated,
and evaluates nothing between those seats but default arguments (`finish_call` in
`crates/wizc/src/vm/compile/calls.rs`), which cannot name the caller's locals. So while a helper
runs, a borrow is still in its own destination register. A change that ran such a helper after
an argument is seated would need the window's registers in the set.

### What a guard licenses now

A list guard checks that its owner holds an integer list, unique or shared, with at least the
length its region's accesses need. A guarded read needs nothing more. A guarded write
compares the owner's tag with the unique tag before it writes through the data pointer (one
comparison, with the shared path in a cold block), and for a shared list it calls the
`list_write` helper, which copies the list first, as the VM does. Because that helper reloads
the owner and every register that may hold the list, a write loop with the shared path carries
the owner's view and tag around the loop (`argued` from the code; the cost is not measured, and
the next memory-gate run on the merged tree measures it). A guarded borrow takes its borrowed
tag, shared or not, from its owner's.

The write's comparison reads the owner's own tag, which is current because every helper that
can share the list reloads the registers that may hold it (`argued`). Two tests fail without
the comparison (control `s1-no-write-check`, below):
`a_guarded_write_copies_a_list_native_code_shared_like_the_vm`, where native code copies the
list before a write loop, and
`a_list_shared_by_a_call_result_is_copied_after_the_call_like_the_vm`, where a call the VM
makes keeps a copy of the list between guarded writes.

A loop that only reads a shared list therefore runs natively when the list is in native code's
own representation. A list takes it when native code builds the list, or imports it while it
is unique, and keeps it when the VM copies the list or passes it to a call, since the VM
clones the native object (`argued` from `crates/wizc/src/vm/exec.rs`). So a `let` copy of a
list native code built, and a parameter, which a function stores as a copy at its entry,
holding such a list, both pass the guard. Before, a guard required a unique list, so such a
loop failed its guard at every entry and ran on the VM. A list that is already shared when
native code first imports it stays a guest list (`NativeIntList::from_list` in
`crates/wizc/src/interp/value.rs` keeps a list that is not unique as one), which no list guard
accepts (`argued` from the code). A read loop over a list the VM built and copied before the
loop therefore still runs on the VM (`measured`; the numbers are under
[What this does not settle](#what-this-does-not-settle)).

### A failed guard

A failed guard exits with its own status, `STATUS_GUARD_FAILED`, which the trampoline reports
as `NativeChunk::GuardFailed` and counts as a VM fallback. The VM records the guard's loop
region on the activation's frame (`Frame.native_refused`) and, for the rest of that
activation, does not enter native code at that region's entries
(`NativeProgram::guarded_region`). Native code therefore enters a refused region at most
once per activation (`argued`: `loop_regions` computes maximal strongly connected components,
so control that leaves a region cannot return to it, and the refusal stops the VM's entries
inside it; the count tests check the bound on their programs). Before, the VM ran the
instruction where the guard failed and re-entered native code at the loop's next turn, where
the guard failed again: at least one region start and one fallback per turn, 250,002 of each
in the 200,000 turns of `a_failed_guard_does_not_re_enter_every_turn-01` (control
`s1-no-refusal`, below).

### Tests

| Test | Where | What it shows |
| --- | --- | --- |
| `a_copied_list_reloads_its_tag_after_clone_object` | `crates/wizc/tests/native_agreement.rs` | the `len` shape, reading (`-01`, prints `358`) and writing the sum back into the list (`-02`, `1306 1279 1210`), agrees on both tiers |
| `a_read_only_guard_accepts_a_shared_list` | same | a read loop over a `let` copy, over a parameter, and over two parameters that share one list, each with its own guard, agrees on both tiers |
| `a_failed_guard_stops_re_entry_for_the_activation` | same | a read loop and a write loop over a list shorter than their index bound agree on both tiers |
| `a_read_only_native_loop_over_a_shared_list_stays_native` | `crates/wizc/tests/memory.rs` | 200,000 turns that read a shared list make 50 native yields, one per 4,000-unit quantum, with 1 fallback, and 1 region start and 1 export over a `let` copy or 2 of each over a parameter |
| `a_failed_guard_does_not_re_enter_every_turn` | same | a failing guard makes 2 region starts, 2 fallbacks and 2 exports in `main`, and 4 of each over four calls of a function |
| `a_write_through_an_owner_after_a_copy_of_its_borrow_leaves_the_copy_alone` | `crates/wizc/src/native/list_guard_tests.rs` | a body built by hand copies a borrow and writes through its owner: the copy keeps `[1, 2, 3, 4]` and the owner holds `[99, 2, 3, 4]` |
| `a_guarded_write_copies_a_list_native_code_shared_like_the_vm` | same | native code builds a list and copies it, and a 20,000-turn write loop over the original, whose guard accepts the shared list, copies it at its first write: both tiers print `1 19992 8 19999`, with 1 region start, 1 fallback, 1 export and 5 native yields |
| `a_trap_in_a_refused_loop_region_matches_the_vm` | same | a list of five fails a guard that needs eight: compiled code starts 1 region and exports once, and the VM traps at index 5 in the refused region, with the message and site it gives alone |
| `a_trap_through_a_borrow_exported_across_a_copy_of_its_owner_matches_the_vm` | same | the `len` shape exports its live borrow beside the shared owner in its first turn, and the VM traps at index -1 through that borrow, with the message and site it gives alone |

The count tests assert exact counts, derived from each program's bytecode in their doc
comments. This record's earlier tests pass unchanged, among them
`loops_keep_their_unchecked_list_accesses` and
`every_native_path_to_an_unchecked_access_runs_its_guard`, as do
`a_hot_native_loop_carries_only_what_it_uses` and
`every_memory_workload_agrees_natively_and_on_the_vm`.

### Negative controls

Each control took two fresh `git archive` copies of a commit, `e99d931` for the first three
and `5246ff0` for `s1-no-write-check`, ran the named tests on the unchanged copy first and
then on the copy with one edit, each copy built from its own directory into its own target
directory with `cargo test -v`, and kept both logs, the edit and the sha256 of every test
executable it ran (retained with the round-4 task records, under the controls' names). Every
unchanged copy passed.

| Control | Edit | The edited copy |
| --- | --- | --- |
| `s1-no-alias-reload` | `object_aliases` adds no register beyond the helper's operands | the body built by hand finds its copy changed to `[99, 2, 3, 4]`; `a_trap_through_a_borrow_exported_across_a_copy_of_its_owner_matches_the_vm` and `a_copied_list_reloads_its_tag_after_clone_object` stop the host with "every native borrowed register retains its exact owner" (on the VM the first traps at index -1 and the second prints `358`) |
| `s1-guard-rejects-shared` | the guard accepts only a uniquely owned list, as before | `a_read_only_native_loop_over_a_shared_list_stays_native` fails on its yields, 0 where it requires 50: the read loop's guard fails at its entry and the VM runs the loop |
| `s1-no-refusal` | the VM enters a refused region again at its next entry | `a_failed_guard_does_not_re_enter_every_turn` fails with 250,002 region starts, fallbacks and exports where it requires 2; `a_trap_in_a_refused_loop_region_matches_the_vm` counts 6 of each where it requires 1 |
| `s1-no-write-check` | a guarded write always writes in place, whatever its owner's tag | `a_guarded_write_copies_a_list_native_code_shared_like_the_vm` prints `19992 19992 19999 19999` where the VM prints `1 19992 8 19999`, and `a_list_shared_by_a_call_result_is_copied_after_the_call_like_the_vm` prints `99 99 100` where the VM prints `91 99 100`; the other 12 list-guard tests pass |

## What this does not settle

- A region is a whole strongly connected component, so an instruction that changes the
  owner anywhere in an enclosing loop still removes an inner loop's elision, exactly as at
  the base. Guarding each loop of a nest at its own entry would keep it; that needs a
  loop-nesting analysis and is not part of this change.
- The owner test is conservative for reads: an iteration read or a comparison that names
  the owner ends its guard, which the base allowed. No program in the corpus loses an
  elision to it.
- A failed guard still sends its whole region to the VM at every entry, as before; the
  trade between one guard per entry and per-access checks is unchanged. Since 2026-10-03 a
  failed guard keeps its region on the VM for the rest of the activation instead.
- On 2026-10-03: once a region is refused, the VM runs it more slowly than it runs the same
  loop alone. The VM reads a list that compiled code exported by copying it back into a guest
  list at every read (`Slot::Native` in `slot_value` and `read_absolute`), so each read costs
  time in proportion to the list's length (`argued` from the code). In the debug build, on a
  machine with other builds running, the 200,000-turn program
  `a_failed_guard_does_not_re_enter_every_turn-01` took 824, 842 and 826 ms with the native
  tier, whose read loop the VM runs after the guard fails, against 311, 412 and 320 ms on
  the VM alone, with this change uncommitted on `e5157c6`, and 771, 776 and 786 ms against
  324, 327 and 347 ms at `2c63db3` (`measured` with a probe outside the repository, retained
  with the round-4 task records). Converting an exported slot once is a later change.
- On 2026-10-03: a loop that only reads a list that was already shared when native code first
  imported it still runs on the VM, because the list stays a guest list and the loop's guard
  fails (above). In the debug build, on a machine with other builds running, a 200,000-turn
  read loop over a list the VM built and copied with `let` first made 1 region start, 1
  fallback, 1 export and 0 native yields, and took 447 ms with the native tier against 231 ms
  on the VM alone; the same loop over a parameter, whose caller on the VM built the list and
  kept a copy, took 485 ms against 205 ms; without the copy, the first loop makes 50 native
  yields (`measured` at `2c63db3` with a probe outside the repository, retained with the
  round-4 task records). Importing a shared list of integers in native code's representation,
  so that such a loop runs natively, is a later change beside the slot conversion.
- The soundness argument is `argued` and checked by the path search and the agreement
  tests; it is not mechanized. The first affected commit is established from source.
- The memory gate was not run: it refuses on every commit since `583a4a2` for an unrelated
  defect, and the round's rules defer it until `lane/native-yield` lands. No timing was
  taken; the analysis now computes the regions once per body and scans one region per
  access, where the base searched reachability per instruction per access (`argued`).

## Exact transition counts after native computation entries (2026-10-10)

The two memory integration controls now count the finite native computation entries
separately from the guarded loop's resident execution (`tested`). The source at
`e730539adec65bfb810b06f9bcf037a2749ebbd6` includes the reviewed native producer at
`9cc544b4`; this correction changes only the consumer assertions and this record.
The earlier dated counts and negative-control receipts above remain evidence for their
original sources. These counts do not establish a performance result or a memory-gate
qualification under [ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md).

Each tuple below is `(region starts, VM fallbacks, exports)`. The assertions retain full
VM/native output and failure agreement, zero tree copies, and, for the two shared-list
fixtures, exactly 50 native yields across the 200,000-turn read loop (`tested`).

| Memory control fixture | Exact tuple | Expected stdout |
| --- | --- | --- |
| `a_read_only_native_loop_over_a_shared_list_stays_native-01.wzi` | `(2, 2, 2)` | `18900000 15\n` |
| `a_read_only_native_loop_over_a_shared_list_stays_native-02.wzi` | `(3, 2, 3)` | `18900000 64\n` |
| `a_failed_guard_does_not_re_enter_every_turn-01.wzi` | `(2, 2, 2)` | `525000\n` |
| `a_failed_guard_does_not_re_enter_every_turn-02.wzi` | `(7, 7, 7)` | `531250\n` |

The shared-list `-01` source has a finite indexing computation between the interpolation's
unsupported `Str` and `Concat`; the failed-guard `-02` source has three finite caller
`AddInt` computations between four calls to `partial` (`argued` from source). The failed
guard still refuses its loop for the rest of that activation. The whole-program counts
include these caller entries, so they are not counts of guard attempts alone.

The proposed shared-list `-02` tuple `(2, 1, 2)` failed before acceptance. A debugger run
of the existing memory executable then identified the actual fixture from the SHA-256 of
its source bytes and separated the measured run from the helper's second, counted run
(`tested`). Both runs have the same path:

| Import body and PC | Generated exit body and PC | Exit status |
| --- | --- | --- |
| `(1, 0)` | `(1, 19)` | `STATUS_VM_FALLBACK` |
| `(0, 0)` | `(0, 0)` | `STATUS_VM_FALLBACK` |
| `(0, 8)` | `(0, 22)` | `STATUS_FINISHED`, after 50 `STATUS_YIELDED` exits at `(0, 8)` |

`Vm::import_native` supplies the actual frame body and PC to `start_region`.
`NativeProgram::run_chunk` supplies the generated exit, and `Vm::export_native` exposes
the state immediately before continuation export. The additional start and fallback are
at body 0's entry PC 0, before re-entry at PC 8; the trace has no further caller entry
after the final callee export. It therefore does not support the earlier conjecture that
the final `xs.len()` receiver created this entry (`tested`). These are import and exit
checkpoints, not a trace of every executed instruction. The observation did not dump the
optimized opcodes, register tags or entry masks, so the exact opcode or representation
reason for the PC 0 fallback remains unestablished.

The retained debugger executable has SHA-256
`81b8e8a13004c8084d34dd54cb80971465830bb0f658ea596e7b6f32d6b358d2`;
the source and executable were unchanged across that observation. GDB exited successfully,
but the test still failed its prospective count assertion. Its receipt, 246 labelled events,
interpretation and exact line-anchor addendum are retained under
`build/overseer-m1-20261009/reports/native-memory-consumer-repair-e730539a/debugger-observation`.
The earlier failed focused receipt remains in `focused`; it is not a passing qualification.

With the traced tuple, the repo-root command
`cargo test -p wizc --test memory --locked -- a_read_only_native_loop_over_a_shared_list_stays_native a_failed_guard_does_not_re_enter_every_turn --exact`
passed both controls, and `cargo test -p wizc --test memory --locked` passed all 31 tests
(`tested`; retained in `focused-amended` and `memory-amended` beside the debugger record,
with explicit integration target and source/executable hashes). These finite controls
preserve the original guard and value-semantics checks; they do not refresh the historical
isolated negatives, prove general native agreement, or qualify scale, soak, the combined
merge tier or an owner declaration.
