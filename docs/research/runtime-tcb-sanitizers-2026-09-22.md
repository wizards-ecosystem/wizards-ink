# Runtime TCB sanitizers, 2026-09-22

Implementation record for
[G-026](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface), written
2026-09-22. This is evidence, not law: the roadmap owns the row, and no milestone is
declared here. It records four things that landed on `lane/runtime-tcb` after
[ADR-0146](../decisions/0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)
was implemented at `61e2335`: the scheduled Miri job now runs a measured set of tests
behind an unsafe-coverage gate; the copy-on-write arm of `Heap::make_mut` has the focused
test the scope analysis found missing; one AddressSanitizer run over the interpreter is
retained; and the compiler's own allocator has allocation-failure injection through the
public checking API. The one G-026 item that still waits, Miri over the host-drivable
native heap paths, is planned in detail at the end and lands after `lane/native-sign`
merges, because both edit `crates/wizc/src/native.rs`. It landed on 2026-10-04, and
[the native heap paths record](native-heap-paths-2026-10-02.md) holds it.

## The Miri job runs a measured set

The job in [`ci.yml`](../../.github/workflows/ci.yml) used to run
`cargo miri test -p wizc --lib --locked interp::`. The measurement of 2026-09-17, taken
on the WSL runner at both the ADR's base and its implementation commit and retained
outside the repository, showed that the command cannot finish inside the job:

- The full `interp::` run reached 164 percent of the job's 21,600-second limit with a
  third of its tests still unrun, at the base commit and at the ADR-0146 commit alike.
- One `interp::key` test alone took over three hours under Miri and 0.09 seconds natively.
  Miri's harness clock is virtual, so the wall-clock stamps around a run are the evidence,
  never the harness's "finished in" line.
- Every one of the cheap `interp::heap::` tests caught the leak class ADR-0146 fixed, the
  two leaked literal allocations at the base commit, in 97 seconds. A set chosen by block
  coverage alone missed it, because a leak is a property of what stays reachable at exit,
  not of which lines ran.
- Five tests that compile no Wizzy program reached, in 42 seconds, all 24 unsafe blocks
  in the runtime-TCB files that the gate below names: `interp/heap.rs`,
  `interp/value.rs`, `compiler_control/allocation.rs` and `check/types/unify.rs`.
  `interp::value::tests::list_window_laws_ignore_hidden_storage_and_handle_aliasing`
  reaches 14 of the heap's blocks;
  `check::types::unifier_tests::controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation`
  reaches the three compiler blocks in `compiler_control/allocation.rs` and
  `check/types/unify.rs`; and
  `interp::heap::fault_tests::built_construction_after_reuse_completes_and_releases`,
  `interp::heap::literal_tests::a_candidate_for_a_rooted_text_is_freed_once_and_uncounted`
  and `interp::heap::tests::a_departing_machine_leaves_orphans_to_whoever_is_still_running`
  reach the rest. The crate carries unsafe blocks outside every gate as well:
  `project/loading/access/directory/unix.rs` (17) and `windows.rs` (10), which wrap the
  platform's directory handles, `native/continuation.rs` (1) and `native.rs` (28), which
  the native-tier plan below takes up, and four test-only blocks in
  `check/transaction/restore_slots/tests.rs`. None of those is counted in the 24.
- Two reads were reached by no test at all: the `drain` and `reset` reads in the
  copy-on-write arm of `Heap::make_mut`, before `new_with` builds the detached node.

The scope the job now encodes is the owner's decision of 2026-09-22, recorded in this
round's request log: Miri runs every `interp::heap::` test, which keeps the leak check
over every allocation path the heap owns and every literal test ADR-0146 names, plus the
two tests outside the heap that close the remaining blocks. It skips by name every test
the crate marks `cfg_attr(miri, ignore)`, which are the ten fault tests that need a
child process, and nothing else. The set runs with `--test-threads=1`, and `MIRIFLAGS`
stays unset, so the leak check stays on. The three `literal_tests` cases that compile
and run a Wizzy program stay in the set: ADR-0146 records skipping them as refused by
the owner, and their cost is measured below rather than avoided.

[`scripts/miri_scope.py`](../../scripts/miri_scope.py) is the one source of that list.
`--filters` prints the libtest arguments, one per line, and both steps of the job read
them into an array, capturing the script's exit status first so a failed listing stops
the step under `bash -e`:

```yaml
      - name: every unsafe block in the gated files is reached by the scoped set
        run: |
          filters_text=$(python scripts/miri_scope.py --filters)
          mapfile -t filters <<< "$filters_text"
          cargo llvm-cov --lcov --output-path target/miri-scope.lcov -p wizc --lib --locked -- "${filters[@]}"
          python scripts/miri_scope.py --check target/miri-scope.lcov
      - run: cargo miri setup
      - run: >-
          cargo miri test -p wizrt --locked --
          --skip every_single_byte_mutation_is_refused_or_canonical
      - name: the scoped interpreter set under Miri
        run: |
          filters_text=$(python scripts/miri_scope.py --filters)
          mapfile -t filters <<< "$filters_text"
          cargo miri test -p wizc --lib --locked -- "${filters[@]}" --test-threads=1
```

The `wizrt` command is unchanged. The job installs `llvm-tools-preview` beside `miri`
and pins `cargo-llvm-cov@0.9.0` through the same installer the `coverage` job uses.
The earlier command's `--skip every_recursive_heap_payload_drops_iteratively_on_a_small_stack`
is gone: that test lives in `interp::value::tests`, which no positional filter of the set
selects, so the skip was inert.

## The coverage gate

A scope chosen by hand can drift: a new unsafe block in the heap, or a test renamed out
of the set, would leave Miri running something that no longer reaches what it is there
for. `scripts/miri_scope.py --check <lcov>` closes that. It reads a native
`cargo llvm-cov --lcov` report of the same filters, run in the same job before Miri
starts, and parses the `unsafe` blocks of `crates/wizc/src/interp/heap.rs`,
`crates/wizc/src/interp/value.rs`, `crates/wizc/src/compiler_control/allocation.rs` and
`crates/wizc/src/check/types/unify.rs`. A block counts as reached when any line from its
`unsafe` keyword to its closing brace has a nonzero count; the parser blanks comments and
literal contents first, so an `unsafe {` inside a `SAFETY` comment or a string is not a
block. `unsafe impl` items are listed separately and never required, because they have no
body to execute. The check exits nonzero and names every block reached by no test in the
set, and it fails the same way when a gated file with blocks is missing from the report
or a block has no counted lines at all. Because the filter list skips every
`cfg_attr(miri, ignore)` test, the native run cannot credit a block through a child
process that Miri never spawns.

[`scripts/test_miri_scope.py`](../../scripts/test_miri_scope.py) carries the controls
the `tidy` job runs: a positive control in which every block is reached and each site is
named, a negative control in which one block has zero counts and the check fails naming
`src/heap.rs:16-22`, a missing file, a block with no counted lines, a malformed report,
merged repeated records with Windows paths, the parser's handling of comments, string and
character literals, lifetimes and nested block comments, the skip list generated from
`cfg_attr(miri, ignore)` attributes and nothing else, and the presence of the three
program-running literal tests in the set.

The retained gate output at `86c5dee`, from the native run of the same 26 tests Miri
executes (58 seconds on the runner, started 04:39:16Z and finished 04:40:14Z on
2026-09-23),
[`unsafe-coverage.txt`](artifacts/runtime-tcb-sanitizers-2026-09-22/unsafe-coverage.txt),
reads `26 of 26 unsafe blocks reached; 2 unsafe impl items listed`: the 23 blocks and
two `unsafe impl` items in `heap.rs`, the two blocks in `allocation.rs`, the one block
in `unify.rs`, and no block in `value.rs`, which carries none today and is under the
gate for the day it does. The 26 are the 24 the scope analysis counted plus the two
`make_mut` reads, now reached by the test below.

## The copy-on-write test

`WzList` detaches a shared list before it calls `make_mut`, so the interpreter's own
paths never reached `make_mut`'s copy-on-write arm, and the two reads that copy the
source node's `drain` and `reset` hooks into the detached node had no test.
[`crates/wizc/src/interp/heap/cow_tests.rs`](../../crates/wizc/src/interp/heap/cow_tests.rs)
adds two, both in the Miri set:

- `make_mut_on_a_shared_handle_detaches_a_counted_copy_and_records_the_clone`: a handle
  shared with a reader is made mutable. The writer detaches into its own node, the reader
  keeps the original with a count of exactly one, both read the right values, the
  counters record one copy-on-write clone, two allocations, one retain and one release,
  and a second `make_mut` on the now-unique handle clones nothing.
- `a_detached_copy_carries_the_drain_and_reset_hooks_of_its_source`: the detached node
  drains its child when dropped, which only the copied `drain` hook does, and a later
  allocation that reuses its pooled block keeps the payload's storage, which only the
  copied `reset` hook does.

## The scoped Miri run

The full set passes under Miri with the leak check on. The retained run,
[`miri-scope.log`](artifacts/runtime-tcb-sanitizers-2026-09-22/miri-scope.log), started
at 14:54:59Z and finished at 15:35:58Z on 2026-09-23: 2,459 seconds of wall clock, about
41 minutes, inside the job's 21,600-second limit, with 26 passed, none failed, none
ignored and exit status 0. It ran on the WSL2 runner with `MIRIFLAGS` unset and the
argument vector the workflow reads from `scripts/miri_scope.py --filters`, at `bf6ee1e`,
the branch head when it was launched: `crates/wizc/src` there is identical to
`288e3d8`'s, and `658d583`, the one commit between it and this record's, changes only the
`uses:` pin of the job's install-action step in `ci.yml`. The harness's own
`finished in 3063.23s` is Miri's virtual clock, not wall-clock time.

Nearly all of that time is the three `literal_tests` cases that compile and run a Wizzy
program; the first of them to run also builds the one compiled program the three share.
A timeline of the run, which stamps the log every five seconds and is kept with the
round's task records outside the repository, gives each its wall clock to within five
seconds:

| Test | Wall clock under Miri |
| --- | --- |
| `a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once` | 1,903 s |
| `cancelled_and_panicking_machines_leave_literal_counts_alone` | 451 s |
| `sixty_four_threads_and_sixty_four_machines_share_one_node_per_text` | 20 s |

The other 23 tests and the harness's start-up took the remaining 85 seconds. The host
was shared for most of the run: from about 15:06Z the owner's services in WSL (an ollama
server, Python and Docker) took about two cores beside Miri's one in the two samples
taken during the run, and the Windows side ran this lane's own test suite from 15:08Z to
15:29Z and another lane's tests. The figures are therefore one shared host's wall clock
and not a bound for a hosted runner; the 2026-09-17 measurement put the same three tests
at about 1,500, 399 and 18 seconds. Two earlier attempts, at `288e3d8` and `255ffa9` while
other builds shared the host, were stopped after 25 and 43 minutes on
`a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once`, which takes
0.27 seconds natively. The first attempt at this run, started at 04:45:48Z at `ccefd3c`,
was lost when the Windows host went to sleep at 05:23:55Z, after that test had passed in
1,923 seconds.

## The AddressSanitizer run

One run over the interpreter on the WSL2 Linux runner at `288e3d8`, with the standard
library rebuilt under the same instrumentation from `rust-src`:

```
RUSTFLAGS=-Zsanitizer=address cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p wizc --lib --locked interp::
```

The toolchain was `rustc 1.100.0-nightly (0dfb098f3 2026-08-31)` with
`cargo 1.100.0-nightly (e8cb624d5 2026-08-22)`. The run started at 03:07:34Z and finished
at 03:10:35Z on 2026-09-23 (the evening of 2026-09-22 local time), 181 seconds of wall
clock including the standard-library build. Every one of the 74 `interp::` unit tests in
the library passed, none was ignored, the exit status was 0, and the sanitizer reported
nothing: the log carries no `ERROR: AddressSanitizer` and no LeakSanitizer summary. The
test binary carries `__asan_init` and 320 further `__asan_` symbols, and the log shows
`core`, `alloc`, `std` and `test` compiled from the toolchain's `library/`, so the run
was instrumented end to end, child processes of the fault tests included, since a child
is the same binary. The log is retained as
[`asan-wizc.log`](artifacts/runtime-tcb-sanitizers-2026-09-22/asan-wizc.log), bound by
the manifest's SHA-256. The `interp::` source at `288e3d8` is byte-identical to the
source at the commit this record lands in; the commits between them touch only the
workflow, the scripts, an integration test and the documentation.

The 74 tests include every `literal_tests` case, program-running ones among them, so
LeakSanitizer, whose root set includes `static` data as Miri's does, checked ADR-0146's
leak claim over the same tests with a second tool, natively and in seconds.

The `asan` job that runs the same command nightly sits beside `miri` in `ci.yml`, and
the workflow's `run_soak` input names it: nightly with `rust-src`,
`RUSTFLAGS=-Zsanitizer=address`, and
`cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p wizc --lib --locked interp::`.
The plan named `cfg_attr(sanitize = "address", ignore = "...")` for any test that cannot
run under the sanitizer. That attribute cannot be used in this workspace: `cfg(sanitize)`
is unstable (E0658, tracking issue 39699) and the workspace builds on stable 1.97.1 with
a 1.95 floor, so the attribute would break every ordinary build. No `interp::` test
needed it. When `native::` joins the command, a test that Cranelift's executable memory
keeps out is excluded by name in the job, from the same list that names the tests Miri
ignores, rather than by an attribute stable Rust refuses.

## Compiler-allocator fault injection

`compiler_control/allocation.rs` reserves the storage for every boxed type the checker
materializes through `std::alloc::alloc` and reports a null return as
`CompilerError::AllocationFailed` through the operation's meter. Its unit tests covered
alignment, uninitialized storage and cancellation before and after a reservation, but
never a refused allocation, because the library's test binary cannot refuse one.
[`crates/wizc/tests/compiler_allocation_faults.rs`](../../crates/wizc/tests/compiler_allocation_faults.rs)
is its own binary and owns the process allocator, so it can.

The allocator keeps a plan per thread. The plan names one layout, the layout of a `Ty`
slot (`Layout::new::<MaybeUninit<Ty>>()`, 40 bytes at alignment 8 on the measured
hosts), counts every block of that layout the checking thread creates and frees on every
allocator path (`alloc`, `alloc_zeroed`, `dealloc`, and `realloc` as a free followed by
a creation), acts once at the planned ordinal and only when that block is asked for
through `alloc`, the path `prepare_box` takes, and keeps the thread's net live bytes
until every owner of the trial is dropped. Allocations of any other layout and every
other thread pass through untouched, so the harness itself is never refused. Each trial
builds a request, a database and the analyzed fixture with its prelude, then checks it
through `project::check_modules_with_request`, then drops the request, the database and
the result before the plan is read back.

The depth of the injection rests on a measurement at `61e2335`, taken with a temporary
print in `prepare_box` that was not committed: a tiny check makes 731 allocations of the
`Ty` layout on its thread, 727 of them the compiler allocator's reservations, and the
rest are the memo boxes Salsa allocates with the same layout for the lexed, parsed,
lowered and analyzed module at the start, plus one `reserve_vec` at the end. The success
control therefore counts the layout's blocks, and the failure is injected a quarter, half
and three quarters of the way through that count: deep inside inference, where hundreds
of reservations already exist, and clear of the setup allocations that would abort the
process at `handle_alloc_error` because Salsa makes them infallibly.

The four tests:

- `a_clean_check_publishes_and_retains_nothing`: the success control. The check
  succeeds, `poll` and `try_publish` return `Ok`, nothing was injected, the reservation
  count is the same as the calibration run's, every block created was freed, and the
  thread's net live bytes over the trial are zero.
- `an_allocation_failure_ends_at_the_compiler_allocator_boundary_and_stays_stopped`: at
  each of the three depths the check ends in `Err(CompilerError::AllocationFailed)`,
  whose code is `compiler-allocation-failed`; `poll` and `try_publish` both return the
  same error afterwards, which is the sticky stop; every reservation that was granted
  before the refusal was released and the refused one never existed, so no partial owner
  survives; and the net live bytes are zero.
- `a_cancellation_at_the_same_depth_ends_at_cancelled_with_the_same_cleanup`: the
  cancellation control. At the middle depth the allocator cancels the request through its
  `CancellationHandle` instead of refusing the allocation. The reservation is granted and
  then released at the next poll, the check ends in `Err(CompilerError::Cancelled)`, both
  publication paths return it, and nothing is retained.
- `a_failure_planned_past_the_last_reservation_is_never_injected`: the negative control.
  A failure planned one past the count never fires, the check succeeds and publishes, and
  the plan reports that nothing was injected.

No trial is discarded as a warm-up. A first draft ran one unmeasured trial of each kind
before the measured ones, on the assumption that a first unwind or a first failure
initializes something the runtime keeps. Measured on a fresh thread, with only that test
in the process, the very first trial of each kind, clean, refused at the middle depth and
cancelled at the middle depth, retains zero bytes and frees every block it created
on Windows GNU and on the Linux runner alike: a clean trial creates and frees 793 blocks of the layout with net live bytes zero on every round, a refused trial at the middle depth counts 396 created against 395 freed with the refused block the difference, and a cancelled trial 396 against 396, from the first round onward, so the assumption was false and the draft's warm-ups are gone.

All four pass on Windows GNU (`x86_64-pc-windows-gnu`, five consecutive runs) as part of
`cargo test -p wizc`, and the `test` matrix is designed to run them on Linux and macOS
as well; no hosted run exists yet. The exact live-bytes balance is the same plateau
argument the retention gate makes: a trial that retained a partial owner, a leaked
reservation or a partially built world would show a positive balance.

## ADR-0146's acceptance on the landed commit

ADR-0146's acceptance opens with the full command,
`cargo miri test -p wizc --lib --locked interp:: -- --skip every_recursive_heap_payload_drops_iteratively_on_a_small_stack`,
"exactly as the CI `miri` job runs it, within that job's 360-minute default limit", and
its migration section says "The CI `miri` job is unchanged." The job's scope changed by
the owner's decision of 2026-09-22, recorded in this round's request log, on the
measurement above: the full command cannot complete inside the job at the base or at
the fix. The ADR's acceptance command is therefore now the scoped command the job runs,
`cargo miri test -p wizc --lib --locked -- $(python scripts/miri_scope.py --filters) --test-threads=1`,
within the same 360-minute limit, and its leak claim is checked exactly as the ADR
states it: every literal test the ADR names stays in the Miri set with no `MIRIFLAGS`,
the tests skipped are only the ten that need a child process, and the nightly `asan`
job runs the same `literal_tests` under LeakSanitizer as a second check of the same
claim. The retained run in [the scoped Miri run](#the-scoped-miri-run) passes that
command inside the limit. The ADR itself is not edited here, because a research record
is evidence and not law; the decision it records is unchanged, and the owner's decision
on the job's scope is what a later editorial pass on the ADR can cite.

The ADR's other acceptance items pass on the landed commit as ordinary tests:

| ADR-0146 acceptance item | Test |
| --- | --- |
| Thread exit, any destructor order | `interp::heap::literal_tests::a_literal_kept_in_a_thread_local_is_read_by_its_destructor_in_either_order`, in the Miri set |
| Public path unchanged | `crates/wizc/tests/literal_roots.rs` |
| Cross-thread sharing, data-race detector silent | `interp::heap::literal_tests::two_threads_loading_one_text_share_one_node`, in the Miri set |
| Abnormal exits | `a_panicking_thread_leaves_its_literal_rooted`, `cancelled_and_panicking_machines_leave_literal_counts_alone`, the rooted-literal scenarios in `fault_tests.rs`, and `a_candidate_for_a_rooted_text_is_freed_once_and_uncounted`, all in the Miri set except the child-process scenarios |
| Counters | `interned_strings_use_the_immortal_count_without_rc_traffic` and `a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once`, in the Miri set |
| Bounded retention | `sixty_four_threads_and_sixty_four_machines_share_one_node_per_text`, in the Miri set |
| Lints and gates | The gate list at the end of this record |

## G-026's acceptance, item by item

| G-026 clause | State | Evidence class |
| --- | --- | --- |
| Every `unsafe` block names its invariant under a structural test | Held since 2026-09-14 through the workspace-denied `clippy::undocumented_unsafe_blocks` lint | `tested`: Clippy denies a block without its `SAFETY` comment at every commit tier and in CI; the lint checks that the invariant is named, not that it holds |
| Miri covers the native heap paths Cranelift does not need | Open at this record; held on 2026-10-04 at `bea738b` by [the native heap paths record](native-heap-paths-2026-10-02.md), whose scoped Miri run executes every host-drivable helper and the tier's state tests, with `native.rs` under the gate | `tested`, under Miri's exposed provenance as that record's limits say; its exemption of the five JIT-only blocks is `argued` |
| One AddressSanitizer run on Linux is retained | Held for `interp::` by the run above, and for `interp::` and `native::` by the run [the native heap paths record](native-heap-paths-2026-10-02.md) retains | `tested` |
| Allocator fault-injection tests exist | Held: the heap's `fault_tests.rs` scenarios (FD-07) and the compiler allocator's `compiler_allocation_faults.rs` | `tested` |

The row also relies on the scoped Miri job for its "expanded Miri" wording, which now
means the measured set with its coverage gate rather than a run that could not finish.
The row's evidence column in `ROADMAP.md` is outside this task's paths; its update to
point at this record is pending the owner.

## The plan for the native tier

The plan below landed on 2026-10-04 with three differences, which
[the native heap paths record](native-heap-paths-2026-10-02.md) gives with their measurements:
the scoped set takes the tier's state and helper tests rather than every `native::` test, the
helper tests sit in a module of their own, and the AddressSanitizer job turns the sanitizer's
fake stack off for the native tier's tests, in a step of their own, rather than excluding
tests by name.

`crates/wizc/src/native.rs` at `61e2335` carries 49 `unsafe` sites by line: 28 `unsafe {`
blocks and 21 `unsafe extern "C" fn` helper declarations, and no `unsafe impl`. They fall
into two classes:

- **JIT-only**, which exist to hand memory to or take it back from code Cranelift
  compiled: the three `set_len` publications of map, node and value storage (lines 313,
  573 and 1483 at that commit, 310, 570 and 1480 in the plan's numbering), the
  `set_len` of tree fields the JIT wrote (line 2332), and the entry transmute at line
  4195 (4191) that turns a finalized function pointer into `NativeFn`. Their `SAFETY`
  comments gain the words "JIT-only" so the class is visible at the site. The
  `view.as_ref()` read at line 1954 follows a specialized register tag that either a
  compiled body or a helper test can install; the gate's output decides whether a
  helper-level test already reaches it.
- **Host-drivable**, the `unsafe extern "C"` helpers between lines 2528 and 3526 over
  `NativeState`, the task arena, the tree schemas and the packed storage:
  `construct_tree_at`, `construct_struct`, `construct_enum`, `construct_aggregate_pair`,
  `construct_project_struct`, `take_project_object`, `list_push`, `clone_object`,
  `list_read`, `list_write`, `list_new`, `map_new`, `map_write`, `map_read`,
  `is_variant`, `release_object`, `construct_closure`, `iter_len`, `iter_elem` and
  `task_join`. Each begins with an `unsafe { state.as_mut() }` block, and `native::tests`
  already calls some of them from Rust over `materialized_tree_state()`, for example
  `joining_a_compact_task_consumes_its_handle` calls `task_join` and
  `tree_helper_bounds_and_uses_only_state_owned_register_windows` calls
  `construct_tree_at`.

The steps, once `lane/native-sign` has merged and `native.rs` is quiet:

1. Mark every test that calls `NativeProgram::compile` (seventeen call sites at that
   commit, between lines 9805 and 10819) with
   `#[cfg_attr(miri, ignore = "Cranelift cannot run under Miri")]`. `miri_scope.py`
   then skips them by name in both the coverage run and the Miri run, so the coverage
   gate measures only what Miri executes.
2. Add `native::` to `TESTS` in `miri_scope.py` and `crates/wizc/src/native.rs` to
   `FILES`, and run `--check`. Its output names every host-drivable block reached by no
   remaining test.
3. For each named block, add a helper-level test in `native::tests` that drives the
   helper from Rust over a materialized state, in the shape the existing `task_join` and
   `construct_tree_at` tests use, including the failure returns (`HELPER_FAILURE` on a
   null state, an out-of-range register or a wrong tag) beside the success path.
4. Exempt the JIT-only blocks from the Miri-reachability requirement by their `SAFETY`
   wording: `--check` treats a block whose comment starts with `SAFETY: JIT-only` as
   listed but not required, exactly as it treats `unsafe impl`, and reports it under its
   own heading so the count of exempt blocks is visible in the retained output.
5. Rerun the scoped Miri command with `native::` in it, and rerun the AddressSanitizer
   command with `native::` added, excluding by name any test Cranelift's executable
   memory keeps out, and retain both logs under a new artifacts directory with the same
   manifest shape.

## Limitations

- The scope evidence of 2026-09-17 is retained outside the repository, in the owner's
  private records mirror; this record summarizes its numbers and the retained runs here
  are the reproducible part.
- The runs are from one WSL2 Linux host with the nightly toolchain named in the manifest.
  No hosted runner has executed the `miri` or `asan` job with these steps; the workflow
  is lint-clean under actionlint and shellcheck, and the retained commands have the same
  argument vector as the workflow's steps, read from the same script.
- The compiler-allocator injection is exact about the layout and the depth, and the
  measurement shows the depths land on `prepare_box` reservations today; a future
  reservation of the same layout through `reserve_vec` at one of those depths would end
  at the same boundary with the same assertions, and an infallible allocation of that
  layout at one of those depths would abort the binary loudly rather than pass.
- The native tier's host-drivable paths are not yet under Miri or the sanitizer; the
  section above is a plan, not a result. On 2026-10-04 they are, in
  [the native heap paths record](native-heap-paths-2026-10-02.md).
