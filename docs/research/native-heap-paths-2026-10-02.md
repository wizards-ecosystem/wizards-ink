# Native heap paths under Miri and AddressSanitizer, 2026-10-02

Implementation record for the last open clause of
[G-026](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface), "Miri
covers the native heap paths Cranelift does not need", planned in
[the sanitizers record](runtime-tcb-sanitizers-2026-09-22.md#the-plan-for-the-native-tier)
and written 2026-10-04. This is evidence, not law: the roadmap owns the row, and no milestone
is declared here. The native tier's helpers, the `unsafe extern "C"` functions compiled code
calls with a pointer to its state, now run under Miri and AddressSanitizer without Cranelift.
Every library test that compiles native code is skipped under Miri with its reason;
`scripts/miri_scope.py` adds the tier's state and helper tests to the scoped set and gates
`crates/wizc/src/native.rs`, listing the five blocks only compiled code reaches under their
own heading; and each helper has Rust-driven tests of its success paths and its failure
returns over a state the test builds. At `bea738b` the gate reads
`50 of 50 unsafe blocks reached` and the scoped set passes under Miri with the leak check on in
47 minutes of wall clock; at `c5c49eb` the library's `interp::` and `native::` tests pass under
AddressSanitizer with the leak check on, the `native::` tests with the sanitizer's fake stack
off.

- Date: 2026-10-04, filed under the name chosen on 2026-10-02
- Lifecycle: implementation record
- Change: `05ff219` (the Miri marks, the gate on `native.rs`, the nightly AddressSanitizer
  job), `56d6f05` (the helper tests, the sanitizer's fake stack turned off) and `bea738b`
  (the native scope and three more Miri marks), on `lane/runtime-tcb` from `ff3358c`;
  `b1b77b0`, between the first two, fixes the round's B3 after its review and adds one test
  to the marked set; `c5c49eb`, after the review of these runs, splits the `asan` job in two
  steps so that the interpreter's tests keep the sanitizer's fake stack
- Evidence classes: `tested` unless a paragraph says otherwise

## Terms

- *Host-drivable helper*: an `unsafe extern "C"` function compiled code calls with a pointer
  to its `NativeState`, which a Rust test can call as well with a state it builds itself.
  Twenty live in `native.rs` (`construct_tree_at`, `construct_struct`, `construct_enum`,
  `construct_aggregate_pair`, `construct_project_struct`, `take_project_object`, `list_push`,
  `clone_object`, `list_read`, `list_write`, `list_new`, `map_new`, `map_write`, `map_read`,
  `is_variant`, `release_object`, `construct_closure`, `iter_len`, `iter_elem` and
  `task_join`) and two in `native/continuation.rs` (`start_task` and `stage_call`).
- *JIT-only block*: an `unsafe` block whose `SAFETY` comment starts with `SAFETY: JIT-only`,
  because it hands memory to code Cranelift compiled or takes back what that code wrote. Only
  a run of compiled code reaches it, and Miri cannot run compiled code.
- *Scoped set*: the library tests `scripts/miri_scope.py --filters` selects. The coverage run
  and the Miri run take exactly that set.

## Tests Miri cannot run are skipped by name

Miri interprets Rust; it cannot execute the machine code Cranelift emits. Every library test
that calls `NativeProgram::compile` carries
`#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]`, and
`miri_scope.py` skips each by name, so the coverage run counts only what Miri executes. At
`bea738b` that is 83 tests: 26 in `native.rs`, 19 in `native/continuation/tests.rs`, 14
in `native/list_guard_tests.rs`, 2 in `native/schema_tests.rs`, 5 in `native/sign/tests.rs`,
and 17 VM tests that compare against the native tier (9 in `vm/exec/depth_tests.rs`, 6 in
`depth_tests/plans.rs`, 1 in `depth_tests/cancellation.rs` and 1 in `vm/exec.rs`).

They were found two ways (measured). A probe patched into `compile_bounded` printed the
running test's name at every native compilation during a full library run and named 77
tests. A pass over the source, following calls within each file, named 85 candidates: the
77, five more whose probe lines had interleaved with other output, and three that reach
native compilation only on a path their arguments never take
(`a_call_names_a_scope_plan_only_without_writebacks`,
`a_default_body_failure_runs_the_callers_pending_plan` and
`resource_ownership_crosses_the_call_boundary_before_admission_and_entry_fuel`, which run
only the VM). The 82 marked at `05ff219` are the 77 and the five; the 83rd,
`an_inout_loop_releases_its_elements_inline`, came with `b1b77b0`. The probe's patch was
removed by applying it in reverse, and the file's blob checked against the commit's.

Three more tests are marked for what else stops Miri, each found when a run stopped there
(measured): the two stack queries in `native/stack.rs`, because Miri cannot call
`pthread_getattr_np`, and `loops_keep_their_unchecked_list_accesses` in `native.rs`, which
reads its programs from disk where Miri's isolation refuses to open files. A test that
reaches any of these operations without its mark stops the whole Miri run with an
unsupported-operation error, so a missed mark cannot pass unnoticed.

## The scoped set takes the tier's state and helper tests

`miri_scope.py` adds three prefixes to the scoped set: `native::continuation::`,
`native::helper_tests::` and `native::tests::`, which hold the tests of the native state, its
objects, views, trees and tasks, the continuation export and the helpers. At `bea738b` the
set is 98 tests: the 26 of the interpreter's set and 72 native tests (38 helper tests, 33 in
`native::tests` and 1 in `native::continuation::tests`).

The tier's analysis tests stay out: `native::dataflow::`, `native::preparation::`,
`native::sign::` and the schema analysis in `native::schema_tests::`. They check compiler
analyses over bytecode, run no `unsafe` code and reach no native heap path, and Miri runs
them very slowly. In a run of every `native::` test at `05ff219`,
`native::dataflow::tests::the_fixed_point_agrees_with_round_robin_on_random_control_flow`,
which takes 0.18 seconds natively, ran for 47 minutes under Miri without finishing before the
run was stopped (measured). The sign and preparation tests take 0.65 and 1.40 seconds
natively, so at that rate they would run for hours more, past what the job can hold beside the
interpreter's set (`argued`). The three chosen prefixes, measured at `56d6f05` with the same
skips, took under two minutes for the continuation test and the 38 helper tests and about a
quarter of an hour for `native::tests`, most of it in
`deep_tree_transfer_and_materialization_use_bounded_host_stack`, which builds and converts a
tree 20,000 levels deep (11 minutes there, 13.5 in the final run).

## The coverage gate holds `native.rs`

`miri_scope.py` adds `crates/wizc/src/native.rs` to the files its gate reads. `--check` still
requires every `unsafe` block of a gated file to be reached by some test in the scoped set, as
[the sanitizers record](runtime-tcb-sanitizers-2026-09-22.md#the-coverage-gate) describes,
with one exemption: a block whose nearest `SAFETY` comment starts with `SAFETY: JIT-only` is
listed under its own heading, `JIT-only blocks, listed and not required`, and not required. A
comment that only mentions the words exempts nothing.

Five blocks carry the mark, each because compiled code is the only thing that reaches it
(`argued` from the code):

- The three `set_len` calls in `NativeIntMapData::sync_len`, `PackedAggregate::sync` and
  `NativeObject::sync` publish entries, nodes or list values compiled code appended. They run
  only for a view whose `dirty` field is set, and only compiled code stores to it: every Rust
  constructor of a view writes 0.
- The `set_len` in `NativeState::sync_tree_storage` publishes tree fields compiled code
  appended. It runs only when the tree view's `field_len` differs from the arena's length,
  and only compiled code advances `field_len`; `refresh_tree_view` sets it from the arena.
- The transmute of a finalized function into its `NativeFn` entry is part of compiling.

`scripts/test_miri_scope.py` checks that the gate lists exactly these five at the head, that a
JIT-only block is reported under its heading without being required, that a comment which
merely mentions the mark exempts nothing, and that the scoped set holds the three native
prefixes and none of the analysis modules, beside the controls the sanitizers record lists.

## Every helper is driven from Rust

`crates/wizc/src/native/helper_tests.rs` calls each helper through a safe wrapper over an
exclusive borrow of a state the test builds: `NativeState::new` with five tree schemas
(`Box { Int }`, `Choice::Some(Int)`, `Wrapper { Box }` stored as a `Box`, `Nest { tree }` and
a fieldless `Empty`), registers written through the state's own methods or, where a test
forges a handle, set directly, and allocations elided unless a test turns
`materialize_elided_allocations` on. That is the plan's "materialized state": no compiled code
made it, so Miri can run every line. Each test drives the helper's success paths, under both
allocation settings where the helper branches on them, and its failure returns, and asserts
after every refusal that the registers are as they were. One test calls every helper with a
null state. `stage_call` and `construct_tree_at` also take register windows: the tests give them
the state's own registers or an array standing in for the direct-call windows.

A *stale slot* below is a register that still names an object slot after the object was taken
out of it, the one state that reaches a helper's defensive check of the slot's contents.

| Helper | Success paths | Failure returns driven | Failure returns no state reaches |
| --- | --- | --- | --- |
| `construct_tree_at` | the state's own window: no fields, a scalar field, a wrapper over a stored `Box`, a tree field; a direct call's window; with allocations materialized, a guest value from an object field | null; `start + count` overflowing; destination or end out of range; a window neither the state's own nor a direct call's (the alien and interior pointers of `tree_helper_bounds_and_uses_only_state_owned_register_windows`); no storage schema; a field count unlike the schema's; tag lists missing or short (`tree_helper_rejects_inconsistent_schema_metadata`); a field tag unlike the schema's, with allocations elided and materialized; materialized in a direct call's window; a materialized destination naming no object | the register count doubled past `usize` (cannot exceed it on a 64-bit host); the second schema lookup (the first one found it); an arena append past 2^32 fields (a 32 GiB arena); the field start after that check |
| `construct_struct`, `construct_enum` | a fieldless packed value; a packed field wrapped in place; a tree from scalar fields; a guest value from scalars or from an owned object; materialized | null; overflow; destination or end out of range; a field register that is neither scalar nor owned (uninitialized, borrowed) | none |
| `construct_aggregate_pair` | a packed source wrapped twice in place; a scalar source; an owned guest source | null; each of the four registers out of range; either kind tag above 1; a source neither scalar nor owned | none |
| `construct_project_struct` | allocations elided and materialized | null; overflow; each named register out of range; the end out of range; the field past the count; a field that is not a scalar (uninitialized, an object) | none |
| `take_project_object` | a tree's scalar field; a nested tree's inner tree; a guest object's scalar and object fields; a packed child; an optional's payload | null; destination or source out of range; a tree whose schema is missing; a tree field past its count; no object; no such field (a guest struct, a packed leaf, an empty optional, an `Int` list); a stale slot | none |
| `list_push` | an `Int` into an `Int` list in place; compact tasks into an empty list and into a task list; guest values into a task list and into a guest list | null; each register out of range; a list that is no object; a borrowed list; a value neither `Int` nor owned; a stale list, for an object and for an `Int` value; a list that cannot take the value (a map, given an `Int` or an object; a non-empty `Int` list, given an object); a stale value; a list pushed into itself | the compact path's second take (a task and a list are never one register); the write-back move (the list was checked owned) |
| `clone_object` | a scalar; a tree handle; an `Int` list, both copies then shared; a guest object | null; out of range; no object; a stale slot | none |
| `list_read` | an owned `Int` list and an owned guest list, each consumed; a borrowed list, only the borrow consumed | null; out of range; an index not an `Int`; a negative index; no object; a stale slot; out of bounds; an element that is no scalar; not a list | the owned take after the sync found the object; the arm for a register neither owned nor borrowed (an object handle is one or the other) |
| `list_write` | an `Int` list and a guest list, in place | null; out of range; an index or a value not an `Int`; a negative index; no object; a borrowed root; a stale slot; out of bounds in both lists; not a list | none |
| `list_new`, `map_new` | an empty collection | null; out of range | none |
| `map_write` | an entry written in place | null; out of range; a key or a value not an `Int`; no object; a borrowed root; a stale slot; not a map | none |
| `map_read` | a present and a missing key, compact and materialized | null; out of range; a key not an `Int`; no object; a borrowed source; a stale slot; not a map | the take after the sync found the object |
| `is_variant` | an owned and a borrowed tree; packed, guest and optional enums, elided and materialized | null; out of range; a tree whose schema is missing; a struct tree; no object; a guest struct; a packed struct; a stale slot | none |
| `release_object` | an object, a scalar, an uninitialized register | null; out of range; an opaque register | none |
| `construct_closure` | captures moved and kept | null; materialized; out of range; a missing plan; a capture that is not a scalar | none |
| `iter_len` | a guest list, an `Int` list and a task list, owned and borrowed | null; materialized; out of range; no object; a stale slot; not a list | the length conversion (a list's length fits an `i64`) |
| `iter_elem` | a guest list's scalar and object elements, an `Int` list's element, a task list's task | null; materialized; out of range; an index not an `Int`; a negative index; no object; a stale slot; out of bounds; not a list | none |
| `task_join` | a finished guest task (and a finished compact task, `joining_a_compact_task_consumes_its_handle`) | null; materialized; out of range; no object; running and cancelled guest and compact tasks; a guest result that is no scalar; not a task; a stale slot | none |
| `start_task` | a closure started with a compact and with a materialized handle | null; a refused root admission; destination or source out of range; a source that is not a closure | none |
| `stage_call` | a two-frame chain from the direct-call windows into the call frames | null; a stray callee or caller window; a callee wider than a window; arguments or a destination outside the caller; a root window that is not the state's own; a root frame of another body; a staging that already failed | none |

Every refusal leaves the registers unchanged but one: a push that names one register as both
its list and its value takes the list as the value before it falls back. No compiled push does
that, since a list cannot hold itself (`argued`), and `a_push_of_a_list_into_itself_falls_back`
records the behavior as it is. The failure returns in the last column are `argued` from the
code; no test drives them.

## The gate's output

At `bea738b` the native coverage run of the scoped set, 98 tests, passed, and the gate read
([`unsafe-coverage.txt`](artifacts/native-heap-paths-2026-10-02/unsafe-coverage.txt)):

```
50 of 50 unsafe blocks reached; 2 unsafe impl items listed
JIT-only blocks, listed and not required: 5
```

The 50 are the 26 blocks the sanitizers record counts in the interpreter's and the compiler's
files and 24 in `native.rs`: the read through a view pointer in `NativeState::object_handle`,
the state pointer of each of the 20 helpers and the register window of `construct_tree_at`, and
the two blocks of `native::tests` that call a helper. The five JIT-only blocks are listed apart
and none is reached. At `05ff219`, before the helper tests, the same gate read
`32 of 50 unsafe blocks reached` and named the 18 helpers no test reached; `construct_tree_at`
and `task_join` already had tests in `native::tests` (measured; the run's log is kept with the
round's task records).

## The scoped Miri run

The scoped set passes under Miri with the leak check on. The retained run,
[`miri-native.log`](artifacts/native-heap-paths-2026-10-02/miri-native.log), ran the set's 98
tests at `bea738b` from 12:34:58Z to 13:22:09Z on 2026-10-04: 2,830.5 seconds of wall clock,
about 47 minutes, with 98 passed, none failed, none ignored and exit status 0, `MIRIFLAGS`
unset and the argument vector the workflow reads from `scripts/miri_scope.py --filters`. The
harness's own `finished in 4302.47s` is Miri's virtual clock. Sampled every 15 seconds as the
log grew, the interpreter's 26 tests ran until about 13:06:30Z, nearly all of that in the three
literal tests that compile and run a Wizzy program, as the sanitizers record found; the 72
native tests took the last 15.5 minutes, 13.5 of them in
`deep_tree_transfer_and_materialization_use_bounded_host_stack`. The whole `miri` job took
about 64 minutes against its 360-minute limit: 36 seconds of coverage, 981 seconds of the
`wizrt` command and the scoped set's 47 minutes (measured, on the one host Limits names).

The log carries one warning, which Miri prints once: an integer-to-pointer cast in
`NativeState::object_handle`, where a view pointer that compiled code keeps as an integer in a
register becomes a pointer again (see Limits).

## The AddressSanitizer run

The library's `interp::` and `native::` tests pass under AddressSanitizer with the leak check
on, in two steps of one build: `interp::` with the sanitizer's defaults,
`ASAN_OPTIONS=detect_leaks=1`, and `native::` with
`ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=0`, for the reason the next section
gives. The retained run,
[`asan-native.log`](artifacts/native-heap-paths-2026-10-02/asan-native.log), which holds the
two steps' logs one after the other, ran at `c5c49eb` from 15:30:02Z to 15:48:24Z on 2026-10-04
with `RUSTFLAGS=-Zsanitizer=address`: the `interp::` step passed its 74 tests in 10.9 seconds
and the `native::` step its 185 in 1,091.0 seconds, none failed or ignored, each with exit
status 0 and no sanitizer report; the log carries no `ERROR: AddressSanitizer` and no
LeakSanitizer summary. The `native::` tests include every test that compiles and runs native
code, so the sanitizer watched the Rust side of those runs, the helpers compiled code calls
included. The test binary carries `__asan_init` among 336 `__asan_` symbols and 5 `__lsan_`
symbols. It is the binary the run at `bea738b` built, since `crates/` is the same at both
commits, and `core`, `alloc`, `std` and `test` were compiled from the toolchain's `library/`
under the same flags in this lane's earlier run at `05ff219`, on the same runner and toolchain
(measured). That run at `bea738b`, beside the Miri run, ran both sets in one command with the
fake stack off for both, 259 tests passed in 1,133.5 seconds; the two steps replaced it, and
its log is kept with the round's task records.

### The sanitizer's fake stack is off for the native tier

On Linux, AddressSanitizer moves a function's address-taken locals to a fake stack of its own
by default, to catch a use of a frame after its function returned. The native tier places its
direct-call stack floor by the address of such a local: it asks the platform for the thread's
stack bounds and, when the address lies outside them, as on a fiber, makes no direct call
(`argued` from the code). Under the fake stack every such address lies outside, so compiled
code makes no direct call at all, and four tests fail: the two stack tests and
`helpers_called_at_the_stack_floor_fit_in_the_reserve` find no bound for a local's address, and
`a_tagged_argument_takes_a_guarded_return_inline_only_where_its_release_clears_it` counts 6,000
call exits where it expects 2, every call having gone through the trampoline. That was the run
of the `interp::` and `native::` tests at `05ff219` with the sanitizer's defaults: all 74
`interp::` tests and 142 of the 146 `native::` tests passed, these 4 failed, and the log
carries no sanitizer report. A control on one binary at `56d6f05` ran the four with
`detect_stack_use_after_return=1` and then `=0`: all four failed at the same lines, then all
four passed (measured; both logs are kept with the round's task records, and `manifest.json`
names them by SHA-256). The `native::` step therefore sets `detect_stack_use_after_return=0`,
at the cost Limits gives, and the `interp::` step keeps the defaults, so the interpreter's
tests keep the check the job made before the native tier joined it.

## The jobs run the same commands

The `miri` job in [`ci.yml`](../../.github/workflows/ci.yml) runs the coverage gate, the
`wizrt` command and the scoped set. The `asan` job sets `RUSTFLAGS=-Zsanitizer=address` and
runs `cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p wizc --lib --locked`
in two steps: `-- interp::` in a step that sets `ASAN_OPTIONS=detect_leaks=1`, and
`-- native::` in a step that sets
`ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=0`. Both jobs are scheduled
(`if: github.event_name == 'schedule' || inputs.run_soak`), so `scripts/nightly.py` runs both,
with the same argument vectors and each command with its step's environment.
`scripts/test_nightly.py` holds that: every scheduled job of `ci.yml` must be a nightly job,
and each nightly command and its environment must equal its step's command and the `env` its
job and its step set; a test fails when the `asan` job is dropped from `nightly.py`, when its
leak check is removed, or when the interpreter's step is given the native step's options. The
steps name the nightly toolchain, `cargo +nightly`, because `rust-toolchain.toml` pins the
workspace to 1.97.1, on which neither Miri nor `-Zbuild-std` runs; `nightly.py` already named
it, so the workflow now reads as the nightly tier runs. The retained runs above are
`nightly.py`'s own, on the WSL2 runner: `--job miri --job asan` at `bea738b`, of which the
`miri` job is retained, and `--job asan` at `c5c49eb`.

## G-026's clauses

| G-026 clause | State after this record | Evidence class |
| --- | --- | --- |
| Miri covers the native heap paths Cranelift does not need | Held at `bea738b`: the scoped Miri run executes every host-drivable helper through `native::helper_tests` and the tier's state through `native::tests`, and the gate finds every block of `native.rs` but the five JIT-only ones reached | `tested`, under Miri's exposed provenance (Limits); the JIT-only exemption is `argued` |
| One AddressSanitizer run on Linux is retained | Held for `interp::` and `native::` by the run above | `tested` |

The other two clauses, the structural `unsafe` test and the allocator fault injection, are
unchanged; [the sanitizers record's table](runtime-tcb-sanitizers-2026-09-22.md#g-026s-acceptance-item-by-item)
gives all four with their classes. The release delegate declared the row held at `80cf76c` under
[ADR-0167](../decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md), on the
Miri and AddressSanitizer runs at that revision ([declaration](milestone-declarations-2026-10-29.md)).

## Limits

- Miri checks the view pointers under exposed provenance. Compiled code reads a specialized
  object through a view pointer it keeps as an integer in a register, and `object_handle`
  turns that integer back into a pointer, so Miri checks those reads with the provenance an
  earlier cast exposed, and says it "might miss pointer bugs" there; the warning is in the
  log. A run with `-Zmiri-strict-provenance` would stop at that cast; the job runs with
  `MIRIFLAGS` unset, as the sanitizers record's runs did.
- Code Cranelift emits and the five JIT-only blocks are outside Miri. Their safety rests on
  their `SAFETY` arguments (`argued`) and on the AddressSanitizer run, which executes compiled
  code in the tests that compile it but instruments only the Rust side: a stray access by
  compiled code is caught only where it lands in memory the sanitizer has poisoned, and
  compiled code's own loads and stores carry no checks.
- The AddressSanitizer job's `native::` step runs without the fake stack, so in the native
  tier's tests it does not detect a use of a stack frame after its function returned. The
  `interp::` step keeps that check, and Miri makes it for the scoped set.
- The gate holds `native.rs` only. `native/continuation.rs`'s window copy runs under Miri
  through `stage_call`'s tests, but that file's other two blocks enter compiled code and it is
  not gated; `native/stack.rs`'s platform queries run under the sanitizer and not under Miri.
- The tier's analysis tests are outside the Miri set, as above; they run natively in the full
  suite and under the sanitizer.
- The runs are from one WSL2 host with the nightly toolchain the manifest names; the
  wall-clock figures are that host's, not a bound for a hosted runner, and no hosted runner has
  executed the `miri` or `asan` job with these steps. The scoped Miri command took 47 minutes
  against the job's 360-minute limit and `nightly.py`'s 4-hour deadline for one command.

## Source applicability 2026 10 09

The three retained log hashes still match their manifest: the unsafe-coverage gate and
Miri run at `bea738bf4434420209c995a3f95b0ebda0006613`, and both AddressSanitizer steps at
`c5c49eb1b39f7daa261e4568c1674506e3e1093d`. Each completed successfully. These remain
`tested` results at those revisions, with the limits above.

A source comparison against `c627f1a523fa55beb7e4e8e4c9577cf2fc0c8283`, the next
three-stream task's base, finds changes in `native.rs`, its helper tests, continuation
tests, preparation and dataflow. The retained runs therefore do not establish a
sanitizer result for that base or for the later combined candidate. The heap and
compiler-allocator files named by the scope are unchanged in this comparison; that
does not make the changed native paths source-identical.

This audit reads retained evidence and compares source; it runs no nightly job.
G-026 remains open. Its declaration still binds the chosen revision to its evidence
under [governance](../../GOVERNANCE.md#releases-and-publication).

### Combined-source audit 2026 10 09

The later read-only audit binds `59c48bace1425983db05e0fafeb93a1f36e1a13e`; its 31
scope and configuration paths remain byte-identical at
`b8b4a942b2280f1aa3c75d97173c2b9860c5d62e`. All six repository-retained raw artifacts
in this record and the [runtime record](runtime-tcb-sanitizers-2026-09-22.md) match their
manifests. Native AddressSanitizer has two successful terminal results, 74 interpreter
tests and 185 native tests. Its source and zero exits come from the manifest's two
steps; the raw log has no source or exit trailer. This explains the absent aggregate
exit field without manufacturing a terminal result.

Static parsing of the scope finds 51 required blocks, five JIT-only exemptions and two
unsafe impl items at both the task base and this candidate, compared with 50 required
blocks at the retained native runs. The additional block predates this task:
`select_field_object` uses two guarded blocks where `take_project_object` used one.
All current gated site lines are unchanged since the task base. Changed surrounding
native transformations, preparation and dataflow still require applicable execution
evidence; source counts do not measure block reach or establish sanitizer qualification.

The heap, allocation, unifier and scope-parser files remain identical to the retained
native source. `value.rs` changed before the task base. The parser gates only its named
files; unsafe helper and continuation-test code outside that set gains no coverage
credit from these counts. External-only nightly and fake-stack control hashes named
earlier in the record were unavailable for independent verification. No job or test ran
for this audit, and no current sanitizer result or held-row declaration follows from it.

## Continuation gate expansion 2026 10 11

The coverage gate now includes `native/continuation.rs`. At the delivery stage's base,
`aa757f14ad838d11051556a812601ee440de109e`, the file contains three host-drivable unsafe
blocks that the named-file gate omitted: `copy_window` forms a slice from the checked
window, and `start_task` and `stage_call` obtain exclusive state pointers. The existing
Miri test selection already includes their helper tests. Adding the file makes measured
reach of all three blocks a gate obligation; it does not establish that reach.

The file's other two blocks prepare the window end pointer and enter compiled code in
`drive_chunk`. Both remain visible as compiled-entry exemptions (`argued`): their current
execution context requires machine code. Pointer arithmetic itself is available to Miri.
The existing bounds, executable-module lifetime and exclusive-pointer safety arguments
are unchanged. The production-file diff changes only the two exemption comment prefixes;
no runtime statement, existing test, selection filter or Miri skip changes.

Static inspection of the expanded six-file scope finds 54 required blocks, two
nonexecutable unsafe items and seven listed compiled-entry/publication exemptions. The
five publication exemptions in `native.rs` remain independently pinned by the existing
test. These are source inventory counts, not measured coverage or a proof of branch and
ownership behavior.

Four added Python controls anchor the five continuation statements independently of the
gate's classification. Synthetic coverage succeeds when all three required blocks have
positive counts. Separate controls refuse each block's zero count, each missing counted
line and a missing continuation-file record; the two compiled-entry exemptions stay
visible with zero counts. An immutable-base control passes the old gate while omitting
continuation entirely, demonstrating the omission. All 21 gate controls and 31 ordinary
native continuation tests passed (`tested`). Existing helper tests retain their null
state, invalid window, refused-root and successful staging assertions.

The task retains source digests, independent review, the original-base omission control
and command receipts. Three initial Python attempts failed on inaccessible temporary
directories; the unchanged suite then passed outside that sandbox restriction. Commit
qualification composes this successful run with formatting, all-target compiler Clippy
and the native continuation tests. Discovery selects the same 21 Python tests, so those
tests were not repeated under another invocation spelling.

Current-source unattended coverage, Miri and AddressSanitizer remain pending. The earlier
dated results retain their original revisions and file scope. Synthetic coverage tests
qualify the gate's refusal behavior, not execution coverage. Miri's exposed-provenance
limit, Rust-only sanitizer instrumentation of JIT interactions and the native tier's
disabled fake stack still apply. No nightly job ran for this stage, and neither G-026 nor
M1 is declared held.
