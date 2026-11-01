# Program-owned abnormal-exit plans, 2026-09-22

Lifecycle: implementation record.

This record retains the evidence for ADR-0145 migration step 1, as amended by
[ADR-0147](../decisions/0147-an-abnormal-exit-plan-follows-the-frame.md), implemented on base
`61e2335`: every VM instruction names its abnormal-exit plan in program data, every `inout`
writeback names its return plan, the runtime's span-keyed lookup into the checker's
`unwind_drops` and `Body.pending_call_drops` are gone, and the `unwinding` argument of the
validator and the ownership pass is removed. An abnormal-exit plan is the ordered list of
owners a frame closes when it leaves an instruction by a trap, a panic, a resource limit or a
cancellation; the change moves where the runtime finds that list, not what the list says.
That the change preserves behavior is `tested` over the complete test suite, not proved: two
isolated probes found the plan chosen at every abnormal exit the suite reaches equal to the
base commit's choice, and every program both commits compile in the suite lowered to
identical bytecode and plans, but exits and programs the suite does not reach are not
covered. The ADRs remain law; this page is evidence and its dated caveats.

## What the program states now

`Program.cleanups` is a table of interned `CleanupPlan { entries, kind }` values
([`vm/code.rs`](../../crates/wizc/src/vm/code.rs)). A scope plan runs its entries as listed.
A pending-call plan belongs to an instruction that holds argument owners it has already
taken; it names a resume plan, the scope plan that applies once the owners have left the
frame. Entry zero is the empty scope plan and every fresh frame starts on it. `Body.unwind`
names one plan per instruction, and each `Writeback` carries `return_plan`, the scope plan
the caller runs when writing that parameter back fails after the callee returned.

Both entry-zero facts the validator requires, `writeback entry zero is empty` and
`plan entry zero is the empty scope plan`, hold by construction: `Program`'s `Default`
creates the writeback table with its empty entry and the plan table with the empty scope
plan, and a unit test checks that the default program passes both checks. Lowering and every
hand-built test program start from those tables; a test that needs a malformed entry zero
sets it explicitly. This is the owner's decision A3 of 2026-09-26, taken because a derived
`Default` left both tables empty: lowering patched them, each hand-built test program had to
patch them again, and one that did not, the composite program in
[`native/continuation/tests.rs`](../../crates/wizc/src/native/continuation/tests.rs), had an
empty plan table.

Lowering gives every instruction the checker's unwind plan at its span, or entry zero when
the checker names none; an argument seat, `CallDefault` or `Call` gets a pending-call plan
whose resume plan is that scope plan; a writeback's return plan is the scope plan at its
place span, byte for byte the plan the base looked up by that span. The compiler interns
plans through a hash map and memoizes each body's scope plan by span. The base's plain
`emit` resolved no plan; only its pending emits (seats, `CallDefault` and `Call`) called
`intern_cleanup`, which scanned the plan table. Now every emit resolves a plan, a memo
lookup when its span was seen before; the [lowering-time section](#lowering-time-on-the-corpus)
measures the cost. The one `Call` the base emitted without a pending plan, the `Range`
constructor in [`vm/compile/expr.rs`](../../crates/wizc/src/vm/compile/expressions.rs), now names
the scope plan of its span; a scope plan is its own resume plan, so that instruction runs
the same plan before and after dispatch, which is what the base's span lookup ran.

The runtime keeps one plan and one list of taken argument owners per frame
([`vm/exec.rs`](../../crates/wizc/src/vm/exec.rs)). The plan is set to `Body.unwind` at the
instruction when it starts and the frame is not delivering a result, before the fuel
checkpoint, so a cancellation there sees the instruction's plan; to the resume plan when a
`Call` dispatches or the frame enters native code; to the writeback's return plan when
writing a parameter back fails; when native code hands frames back, to `Body.unwind` at the
active frame's instruction and to the resume plan of each retained caller's `Call`; a native
child root entered past its first instruction takes the resume plan of the instruction it
resumes at. `CallDefault` keeps its pending-call plan while the default body runs. A `Call`
records the owners it takes from its `inout` places only while its plan is a pending-call
plan, and an abnormal exit runs those taken owners newest first, then the current plan's
entries. Under a scope plan the call records none and the plan runs as listed, which is how
ADR-0147 defines a scope plan. Lowering gives every `Call` with writebacks a pending-call
plan, and the validator refuses one that names a scope plan
(`a call with writebacks names a pending-call plan`): an owner taken from one place before
the take from the next traps is named by no plan, so under a scope plan it would be dropped
without its close call, and no check of a plan against the state at an instruction sees it,
because it exists only inside the instruction. A frame whose first instruction has not
started runs its parameters, as before. The panic keeps its site for diagnostics and for the
close calls cleanup makes.

One exit keeps the base's plan against the letter of ADR-0147. When a builtin's `inout`
result cannot be written back (`finish_builtin` in `vm/exec.rs`), the caller keeps the
resume plan it took at dispatch and never reads the writeback's return plan. That is the
plan the base ran there, where it keyed the exit by the call site, so step 1 preserves it;
ADR-0147 sets the plan to the return plan whenever writing a parameter back fails, and the
conflict is left for the owner. No test reaches this exit, and the review that found it
argues it is unreachable: the `Op::Call` arm takes the place before the builtin runs, and a
Rust builtin cannot shorten the container it was handed.

The ownership pass ([`vm/memory.rs`](../../crates/wizc/src/vm/memory.rs)) computes the
registers a body's plans own from the program: the entries of every instruction's plan, of
each pending-call plan's resume plan, and of each writeback's return plan. A `Release`
inserted after an instruction takes the next instruction's plan when that is a pending-call
plan, otherwise the resume plan of the instruction it follows; a `Release` or `Jump` on a
split branch edge takes the target's plan when pending, otherwise the resume plan of the
branch. The validator's plan checks, ten invariant strings, are listed in the
[oracle record](semantic-oracles-2026-09-05.md#program-owned-abnormal-exit-plans-2026-09-22);
they check the table's shape, not which owners a plan names.

## Plan identity at every abnormal exit

An isolated probe, commit `f0c568a` on the unmerged branch `probe/wirm-plans`, kept the
base commit's `pending_call` as a shadow beside the new frame plan, set and cleared exactly
where the base set and cleared it, and at every abnormal exit compared the drop list the
base would have run (the shadow's taken owners and pending plan, or the checker's
`unwind_drops` at the panic's unwind span) with the drop list the frame plan runs. The
comparison covers entries and moved paths. It was aggregated over
`cargo test --workspace --locked --no-fail-fast` on the probe branch (2,820 passed, 0
failed, 3 ignored, in 23 recording processes: the test binaries and the `wzi` processes the
CLI tests spawn).

| Measure | ADR-0147 baseline at `2d9efaf` | This probe |
| --- | ---: | ---: |
| plan lookups at abnormal exits (pending plan or span plan) | 38,107 | 38,164 |
| of which non-empty | 8,233 | 8,264 |
| entry-parameter exits (first instruction not started) | 184 | 197 |
| lookups where the frame plan differs from the base lookup | 0 | 0 |

By exit source and by the base's choice:

| Source | Base's choice | Exits | Non-empty |
| --- | --- | ---: | ---: |
| the primary failure's own frame | entry parameters | 139 | 47 |
| the primary failure's own frame | pending plan | 8 | 6 |
| the primary failure's own frame | span plan | 1,310 | 155 |
| a caller unwound after its callee's frame was popped | pending plan | 5 | 5 |
| a caller unwound after its callee's frame was popped | span plan | 36,792 | 8,069 |
| a failure suppressed while a cleanup call ran | entry parameters | 58 | 0 |
| a failure suppressed while a cleanup call ran | span plan | 49 | 29 |

The five caller exits with a pending plan are `CallDefault` callers, four from the two
failing default fixtures of `tests/call_depth_defaults.rs` on both backends and one from
the default test below: a default body that fails after dispatch unwinds a caller that
still holds its pending-call plan, as ADR-0147 says it must. The totals are not the
baseline's totals because the suite is not the baseline's suite: tests landed between
`2d9efaf` and `61e2335`, and this change adds the transition tests below, each of which
reaches abnormal exits. Zero differences is the result the acceptance asks for; the totals
are recorded so the next probe can be read against this one. The probe ran before the
review fixes of 2026-09-23, so the tests added then, and the rule that a `Call` records
taken owners only under a pending-call plan, are not in these totals. That rule changes no
lowered program: the only `Call` lowering gives a scope plan, the `Range` constructor, has
no writebacks.

## Bytecode and realignment identity

A second isolated probe (the same branch, commit `4cab460`) added a `WIZC_BYTECODE_DUMP`
hook to `compile_validated` at the base and at the change. For every compiled program it
writes one canonical text: each body's code and spans with `Cleanup` indices replaced by
their entries, each instruction's resolved plan (at the base, the pending plan or, when
absent, the checker plan at the instruction span; at the change, the entries of the
instruction's plan), the effective post-dispatch plan of every `Call` (the checker plan at
the call span at the base, the resume plan at the change), every writeback's return plan
(the checker plan at its span at the base), the body's plan-owned register set, and the
ownership pass's realignment counters. Inserted `Release` and `Jump` instructions are
dumped like any other, so their effective plans are compared too. A dump file is named by
a hash of the program's sources (its source key) and a hash of its content. The base ran
from a clean extraction of `61e2335` with only the hook applied (2,812 passed, 0 failed, 3
ignored). The change ran twice: on the probe branch, and again with the hook applied
uncommitted on the final lowering code of `lane/wirm-plans` after the span memo landed
(`5c719df`), with the same result; that run passed 2,819 tests and failed one,
`every_indexed_research_report_exists`, because the index row had been written before this
record. No lowering, ownership-pass or validator source changed after `5c719df`.

| Measure | Base | Change |
| --- | ---: | ---: |
| distinct source keys compiled by the suite | 2,536 | 2,546 |
| distinct dump contents (distinct programs) | 2,499 | 2,509 |
| source keys on both sides, dumps byte-identical | 2,498 | 2,498 |
| source keys on both sides, dumps differing | 0 | 0 |
| source keys on one side only, whose dump the other side produced under another key | 38 | 38 |
| source keys on one side only, whose dump the other side never produced | 0 | 10 |

The ten change-only programs are the ten fixture programs this change adds under
`guest_depth_vm/`, which did not exist at the base; two of them gained a function after the
probe (see the abnormal-exit tests) and have no base counterpart either way. A source key
depends on the paths the test harness gives a program, so the 38 one-sided keys on each
side are renamed keys: each of their dumps is byte-identical to one the other side produced.
Every program the base compiles is therefore compiled identically at the change: same code,
same spans, same plan at every instruction including every inserted `Release` and edge
`Jump`, same post-dispatch plan at every `Call`, same return plan at every writeback, and
the same plan-owned register set. Of the 16,476 writebacks in the 2,509 distinct change
programs, 2,517 have a return plan that differs from the call's resume plan, each by
exactly one added slot (ADR-0147 counted 18,747 and 2,886 on its own suite); each is the
base's writeback-place plan, retained as ADR-0147 requires.

Realignment counters were recorded by both sides with one definition each, summed over
every compilation the suite performed and over the distinct programs it compiled:

| Counter | Base, per compilation | Change, per compilation | Base, per program | Change, per program |
| --- | ---: | ---: | ---: | ---: |
| compilations, programs | 2,936 | 2,982 | 2,499 | 2,509 |
| releases after a `Call` whose next instruction is not pending | 26,549 | 26,834 | 23,114 | 23,176 |
| releases after a `Call` whose next instruction is pending | 5,928 | 6,020 | 5,043 | 5,063 |
| releases before a pending instruction | 31,126 | 31,364 | 28,731 | 28,783 |
| releases after a pending instruction | 32,477 | 32,854 | 28,157 | 28,239 |
| releases after and before non-pending, non-`Call` instructions | 62,386 | 62,750 | 57,180 | 57,259 |
| split branch edges | 23,369 | 23,599 | 20,379 | 20,429 |
| split branch edges with a pending target | 21 | 21 | 21 | 21 |
| instructions inserted on those pending edges | 89 | 89 | 89 | 89 |
| instructions inserted in all | 183,463 | 184,994 | 163,789 | 164,122 |

The per-program columns differ only by the ten new fixtures; for every program both sides
compile, the counters are embedded in the identical dumps and therefore equal. Every
`Release` inserted after a pending instruction follows a `Call`, as ADR-0147 states: on both
sides the count after a pending instruction equals the sum of the two after-`Call` rows.

ADR-0147's baseline at `2d9efaf` gave 25,944 releases after a `Call` whose next instruction
is not pending, 18,643 releases before a pending instruction and 21 pending edge targets.
Only the 21 is reproduced. The first number is near this probe's 26,549 per compilation (2
percent more) and 23,114 per program (11 percent fewer). The second is reproduced by no
counter this probe recorded: 31,126 per compilation and 28,731 per program are 67 and 54
percent more than 18,643, and the count over distinct source keys in the probe report,
29,055 at the base, does not match it either. The baseline probe's counting rule and suite
were not retained, so the difference cannot be traced, and the realignment claim here rests
on the exact identity between base and change, not on agreement with the baseline. The owner
amended this lane's acceptance to match on 2026-09-26 (decision A5): the release and pending
edge-target counts must be identical at base and change by the same counter, as the tables
above show, and ADR-0147's 18,643 is reproduced by no retained counter.

## Abnormal-exit tests

[`vm/exec/depth_tests/plans.rs`](../../crates/wizc/src/vm/exec/depth_tests/plans.rs) stages
each transition on real bytecode, asserts the frame's plan at the exit, runs the unwind, and
runs the same program to a normal exit, on both backends where the program is eligible.
What each test observes:

- A trap at a pending `Call` before dispatch with a taken owner, invalidating the second
  `inout` place after the first was taken (`taken-owner-trap-01`, and `-02` with a seated
  value argument between the taken owner and the scope owners). The frame holds the call's
  pending-call plan and the first place's window register as its taken owner, and the unwind
  closes that owner before the plan. The same test asserts that each writeback's return plan
  equals the checker's plan at its place span, byte for byte; in `-02` that plan is
  `[8, 2, 1, 0]`, which names the seated `value` temporary, against the call's resume plan
  `[2, 1, 0]`.
- A `Call` whose plan is a scope plan. With writebacks it is refused: `taken-owner-trap-01`
  with the call's plan replaced by its resume plan fails validation with
  `a call with writebacks names a pending-call plan` at that call. Without writebacks it is
  admitted, the shape the `Range` constructor has: in `native-trap-handback-01` on the VM,
  each `divide` call, which seats no owner, is given its resume plan; the caller holds that
  one plan before and after dispatch, the callee's division trap unwinds the caller with it,
  and the other root exits normally. The refusal's own fixture, beside a valid scope-plan call
  without writebacks, is in the validator tests.
- A callee failure after dispatch, by value and through an `inout` place
  (`callee-failure-after-dispatch-01`, `-02`). The caller holds the resume plan, a scope
  plan distinct from its pending-call plan, with no taken owners.
- A `CallDefault` body failure and a `CallDefault` body that succeeds, on the two default
  fixtures [`tests/call_depth_defaults.rs`](../../crates/wizc/tests/call_depth_defaults.rs)
  already runs end to end. The caller keeps its pending-call plan while each default runs.
- A writeback that fails after return (`return-delivery-01`, invalidated by the host while
  the callee runs). At the delivery the caller's plan is the writeback's return plan. That
  fixture's return plan equals the call's resume plan, so the switch cannot show there; a
  second run replaces the return plan with entry zero, which the validator admits, and
  observes the caller's plan change from the resume plan to entry zero. The retained
  `a_failed_writeback_retains_callee_depth_through_owned_return_cleanup` covers the same
  exit's call-depth accounting.
- Cancellation at an inserted `Release` after a `Call` and at one before a pending seat
  (`release-cancellation-01`, `-02`). The frame holds the realigned plan.
- A native trap and a native resource limit handed back to the VM
  (`native-trap-handback-01`, `-02`, `native-limit-handback-01`, `-02`). Each retained
  caller's plan equals the resume plan of its call. Two cases make the handback's own
  assignments observable, because the root enters native code on a plan other than the one
  the handback gives it: the VM runs a first call, and the root re-enters native code at the
  `let` store after it, whose span has no checker plan, so its plan there is entry zero. In
  `native-trap-handback-01` the root then divides by zero in its own native region, and the
  handback gives it the plan of the division; in `native-limit-handback-01` the root calls
  `countdown` natively until the fourth entry is refused, and the handback gives the root, as
  the retained caller, the resume plan of that call. Both plans name `held`, and each case has
  an argument that exits normally.

The handback's assignments to nested native frames stay unobservable. A native call target
must be a direct body, which has no register that may hold a resource, so every plan in
those frames has no entries and resumes to entry zero, which a pushed frame already holds
(`argued` from the native tier's eligibility rule). They are kept because ADR-0147
specifies them. In `native-trap-handback-02` the root's region ends at the `relay` call,
which is not a native call target, so the root's plan there comes from the VM's own `Call`
arm. The fixtures live under
[`guest_depth_vm/`](../../crates/wizc/tests/fixtures/embedded/programs/guest_depth_vm/).

## Negative controls

Each control changes one production line and is caught, or not, by tests that were not
changed for it. Controls (a) and (c), and the first run of (b), were applied alone and
uncommitted on the probe branch; the VM library tests and the `vm`, `resources`,
`differential`, `concurrency`, `termination` and four `call_depth` integration suites were
then run unchanged. The first run of (b) was repeated on 2026-09-27 with a proven fresh
build, described with its result below. The second run of (b), after the review, used an
extraction of `81217f7` (`git archive`) under the worktree's build directory, outside any
branch, with the VM library tests; the same extraction without the change passes all 132 of
them.

- **A `Call`'s resume plan pointed at its pending-call plan.** Applied literally (the
  pending-call plan resumes with itself), the validator refuses every program with a call
  before it runs: `a resume plan is a scope plan`, reported at the first pending
  instruction of the first fixture (body 1, instruction 4). Applied as the nearest
  admissible variant (a scope plan with the pending-call entries, so the caller closes its
  argument window after dispatch), ten unchanged tests fail. Eight stop at the runtime's
  `an initialized slot is materialized` assertion (`vm/exec.rs` line 1139 on the probe
  branch): `refused_transferred_arguments_close_without_copyout_or_body_effects`,
  `cleanup_is_exempt_while_explicit_close_and_helpers_count`,
  `resource_ownership_crosses_the_call_boundary_before_admission_and_entry_fuel`,
  `cancellation_distinguishes_context_order_from_transferred_parameter_order`,
  `a_callee_failure_after_dispatch_runs_the_callers_resume_plan`, and, in the `resources`
  suite, `a_call_depth_panic_closes_transferred_arguments`,
  `a_trapping_value_builtin_closes_linear_arguments` and
  `value_builtin_cleanup_preserves_primary_and_pending_result`. Two fail a plan assertion:
  `defaults_and_named_arguments_keep_source_acquisition_order` and
  `cancellation_at_an_inserted_release_runs_the_realigned_plan`.
- **A writeback's return plan pointed at the call's resume plan.** On the probe branch no
  unchanged test failed: the 131 VM library tests and the nine integration suites passed.
  That run's retained log holds only result lines, so it cannot show that the edited code
  was built, and the run was repeated. The repeat used an extraction of `4cab460`
  (`git archive`) placed outside the build directory it compiled into, a directory made for
  this control alone. It ran the extraction unchanged first, then with the control applied
  at both writeback sites in `vm/compile/calls.rs`. Each of its four logs shows `wizc`
  compiled from the extraction's own path, and all ten test executables differ in sha256
  between the two builds. Both builds pass all 131 VM library tests and all 231 tests of the
  nine suites (the two `differential` soaks ignored); the logs, hashes and diff are in the
  retained evidence under `controls-probe-b-rerun/`. The return plan is consulted only when a writeback fails after its callee returned, and
  the one fixture a code search finds driven to that exit, `return-delivery-01` (used by two
  tests, both through host invalidation), has a place plan equal to the call's resume plan.
  The review added the lowering assertion described above for that reason. At `81217f7` the
  control fails one unchanged test,
  `a_trap_at_a_pending_call_closes_its_taken_owners_before_its_plan`: the first `triple`
  writeback's return plan is `[2, 1, 0]`, the call's resume plan, where the checker's plan
  at the place span is `[8, 2, 1, 0]`. The other 131 VM library tests pass.
- **An inserted `Release` given the plan of the instruction before it.** The validator
  refuses every program in which a `Release` follows a `Call`: the release then names the
  pending-call plan whose window registers the call consumed, and the initialization
  analysis reports `a register read is definitely initialized` (body 4, instruction 15 of
  the first fixture). 234 unchanged tests fail: 38 VM library tests (all ten top-level
  call-depth tests, the three cancellation tests, the seven plan tests of that commit, eight
  lowering tests, six machine tests and four validator tests, among them
  `existing_checked_programs_preserve_structural_contracts`); every test of the `vm` suite
  (102, among them `value_semantics_agree`), of `termination` (9) and of
  `call_depth_defaults` (3), and the one test of each of `call_depth_artifact`,
  `call_depth_children` and `call_depth_portable`; 51 of 76 in `resources`; 25 of 31 in
  `concurrency`; and 3 of the 7 `differential` tests that run.

In the `81217f7` extraction, each of four further deletions, applied alone, fails exactly
one unchanged test, which shows the review's new assertions observe the lines they target.
Removing the switch to the return plan on a failed writeback fails
`a_failed_writeback_switches_the_caller_to_its_return_plan` (the caller's plan at the
delivery stays `7`, the resume plan, where the replaced return plan is `0`). Removing the
handback's assignment to a retained caller fails
`a_native_resource_limit_hands_the_frames_back_with_their_resume_plans`. Removing its
assignment to the active frame fails
`a_native_trap_hands_the_frames_back_with_their_resume_plans`. Recording taken owners under
every plan kind failed `a_trap_at_a_scope_plan_call_runs_its_entries_as_listed`, the test of
that commit. The validator now refuses the program that test ran, and the test was replaced
by the refusal test described above, so no admitted program observes that runtime rule.

In an extraction of `fcaf76c`, deleting that refusal from the validator, so that a scope
plan at a `Call` with writebacks is admitted, fails exactly the two unchanged tests that
cover it: `refuses_a_scope_plan_at_a_call_with_writebacks_beside_one_without`, whose
writeback call is admitted where the refusal at body 0, instruction 0 is expected, and
`a_call_names_a_scope_plan_only_without_writebacks`, whose edited `taken-owner-trap-01` is
admitted where the refusal at its `pair` call (body 2, instruction 20) is expected. The other
132 VM library tests pass, and the same extraction without the deletion passes all 134.

## A retained place plan that names a consumed temporary

ADR-0147 keeps each writeback's return plan equal to the base's writeback-place plan and
defers the question of whether it is right to ADR-0145 section 8. The 2,517 writebacks
whose place plan differs from the call's resume plan all have the same shape in the dumps:
the place plan names one extra register, the temporary of a by-value argument evaluated
before the `inout` place. That temporary is moved into the argument window before the
call dispatches and consumed by the callee, so at the time the return plan runs it is
uninitialized. A temporary experiment, run on the scratch copy of the base and on the
change, wrote

```wzi
fn take(supplied: Marker, borrowed: inout Marker) uses io {
    print("entered")
}

fn main() uses io {
    var values = [Marker(name: "borrowed")]
    take(Marker(name: "supplied"), &values[0])
    print("after")
}
```

staged the call, emptied `values` while `take` ran so the writeback fails, and ran the
delivery. On both trees the place plan is `[3, 0]` against a call plan of `[0]`, register 3
is uninitialized when the writeback fails, and the machine stops at
`internal error: entered unreachable code: an initialized slot is materialized`
(`vm/exec.rs`, `materialize`). That the two trees run the same plan there rests on the
experiment itself and on the bytecode probe, which found every writeback's return plan
equal to the base's place plan in every program both sides compile; the plan-identity probe
never reached this exit. A code search finds one fixture driven to a failed writeback after
return, `return-delivery-01`, used by two tests, and its place plan equals the call's resume
plan, so no test runs a lowered return plan that differs from the resume plan. This is the
case ADR-0147's revisit clause names, "a writeback return plan disagrees with the post-call
state", now with a reproduction: it belongs to the step-5 decision on return plans, and a
superseding record decides whether return plans become the call's resume plans. The
experiment source is retained with the evidence; it is not a committed test, because a test
that asserts an internal assertion is not a test of a decided behavior.

## Lowering time on the corpus

A temporary harness, not committed, compiled the 18 programs under `examples/v0.1`,
`examples/v0.2` and `examples/v0.3` that check without errors, 50 rounds per sample and
five samples, in the release profile, on the same machine as the retained memory gate and
while three other builds ran. Median time per round, all 18 programs:

| Tree | Samples | Median |
| --- | --- | ---: |
| base `61e2335` | 9.11, 9.12, 9.35, 9.43, 9.57 ms | 9.35 ms |
| change before the span memo (`c8526a4`) | 9.70, 10.02, 10.33, 10.37, 11.24 ms | 10.33 ms |
| change with the span memo (`5c719df`) | 9.17, 9.18, 9.28, 9.73, 10.04 ms | 9.28 ms |

Without the memo, `emit` rebuilt and hashed the span's plan for every instruction, which
the base did only at seats and calls; the memo restores the base's cost within the noise of
this measurement. These are single-machine, shared-load numbers and not a general claim.

## Gates

Every gate below ran at `de2f2f0`, the code head, on the Windows GNU host, from the worktree
root with `CARGO_BUILD_JOBS=3`; the commit that adds this section changes nothing else. The
logs are in the retained evidence under `gates-de2f2f0/`. The first run of the complete suite
was stopped by a session restart before it finished (`test-workspace-interrupted.log`, no
test had failed); the result below is its rerun at the same commit.

| Gate | Command | Result |
| --- | --- | --- |
| formatting | `cargo fmt --all -- --check` | clean |
| Clippy | `cargo clippy --all-targets --locked -- -D warnings` | clean |
| Clippy with the stack profile | `cargo clippy --all-targets --locked --features stack-profile -- -D warnings` | clean |
| Clippy for wasm32 | `cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings` | clean |
| VM library tests | `cargo test -p wizc --lib vm::` | 134 passed |
| complete suite | `cargo test --workspace --locked --no-fail-fast` | 2,823 passed, 0 failed, 3 ignored, in 78 test binaries and three doc-test runs; the ignored tests are the two `differential` soaks and `the_rehearsal_passes_its_own_tests_on_both_backends` |
| documentation tests | `cargo test -p wizc --test law --test docs --test links` | 27 passed |
| agent reference | `node scripts/generate_agent_reference.mjs --check` | clean |
| site check | `node scripts/check.mjs` from `site/` with `MSYS_NO_PATHCONV=1`, `site/node_modules` a temporary junction to the main checkout's | 40 script tests passed; 45 Astro files, 0 errors, 0 warnings, 0 hints |
| change contract | the round's trusted checker against this lane's contract as amended on 2026-09-26 | 33 changed paths, all within the declared paths |

The complete suite includes the `vm`, `resources`, `differential`, `corpus`, `fixtures`,
`termination`, `concurrency` and four `call_depth` integration suites that earlier heads ran
on their own. An earlier run of the complete suite, at `b5720ec`, stopped at `core_law` with
Windows error 0xc0000142 (a DLL-initialization failure under memory pressure) after 13
binaries; this run completed every binary.

The retained memory gate has not run for this change. `./benchmarks/memory/run.ps1 -Samples 3`
refuses on every commit since `583a4a2`, because the native arena tier prints a different
`alloc_churn` result from the VM's; the fix is on `lane/native-yield`, not yet on `main`. This
lane's memory gate runs on a throwaway merge of this branch with that fix, so the unchanged
retain, clone and allocation counts ADR-0147's acceptance asks for are not shown yet.

## Retained evidence

The probe branch `probe/wirm-plans` holds the probe code (`f0c568a`, `4cab460`) and is not
merged. The durable evidence is retained with the round's task records in the private
records mirror, in `2026-09-22-round-2/evidence-wirm-plans/`, with a `MANIFEST.sha256` of
every file: the plan-identity tables, the probe report, the per-compilation counter logs,
the suite and gate logs, the control logs of every run, the base-side hook as a patch
against the clean extraction, the experiment and timing sources and logs, the scripts that
recomputed this record's numbers, and the two probe commits as `git format-patch` output.
The dumps themselves, about 70 MB for each of five runs, were not copied.

## Limits

- The probes establish identity with the base for the abnormal exits and the programs the
  suite reaches; they are not a proof over all programs.
- ADR-0147's realignment baseline is reproduced only in its 21 pending edge targets; the
  identity between base and change is exact.
- The validator checks the plan table's shape. A plan that names a register uninitialized at
  its exit is admitted and stops the VM at the `materialize` assertion, and a plan that
  omits a live owner is admitted and drops that owner without its close call; both belong
  to ADR-0145 section 8.
- A failed builtin writeback keeps the resume plan where ADR-0147's text names the return
  plan, as recorded above.
- The handback's assignments to nested native frames are not observable with today's native
  tier.
- The tree walker keeps its span-keyed lookup, per ADR-0147.


## 2026-10-07: ownership declarations, migration step 2

The step-2 candidate is based on `fb0b88ce786eef913ebc4f3632a9373f9614c7bc`.
Bodies now declare each parameter's passing mode and ownership class, and each
capture's storage and ownership class. Lowering obtains classes from the immutable
checked types and bounds; hidden dictionary parameters and captures participate in
the same declarations. Every existing opcode and cleanup-plan entry remains in its
previous representation. This checkpoint does not correct the return-plan contents
or writeback ordering reserved for the later delivery-state checkpoint.

Structural verification uses declared capture arity and storage, checks the exact
callee inout writeback set, requires entry zero for indirect/constructor writebacks,
and checks inout initialization at return without requiring a caller. REPL candidates
compare retained declarations before publication. Successful item-only submissions
publish the compatible registry; rejected, cancelled, limited, or panicking candidates
preserve it. Snapshot construction admits storage and abnormal retirement before
allocation, and prepares normal retirement of both old and candidate registries
before runtime publication. Inventory preparation encloses its module and prelude
phases in one database use, with release controls for success, error, cancellation,
and panic.

Builtin failed writeback now selects its declared return plan before delivery cleanup.
The new control invokes real `ListPush` after the host invalidates its already-transferred
indexed destination. The ordinary declared plan closes the caller's held resource;
substituting empty scope entry zero omits that close, proving plan selection by an
observable trace. Normal delivery prints `after delivery` and closes the held resource.
This control preserves the existing plan-content law rather than implementing the
later delivery-state correction.

Review found that a program could change its builtin mode declaration independently
of the checker-owned signature. The integrated validator checks every builtin
declaration against the canonical checker mode, including unused entries. A control
admits `ListPush` as `inout` and `Print` as by-value, refuses each after its mode is
flipped, and admits each after restoration. Steps 3 through 5 remain required:
unified operands, source moves and pointwise ownership, then independent move-path
disposition and cleanup validation.

The candidate's full library run passed 1,848 tests. After the final declaration-retirement
accounting and missing-site controls changed, the focused REPL/verifier filter passed
179 tests. Formatting and all-target Clippy passed. The documentation checks passed:
claims (1), Core law (4), law (17), links (2), program (8), records (10), and thesis (8).
The integration owner runs the merge checkpoint and retains the source-bound corpus
bytecode, portable bytes, memory counters and cost baseline before step 3. These unit
and documentation results do not substitute for that checkpoint.

## 2026-10-07: nominal resource ancestors

The checker now rejects a separate linear transfer through any enclosing declared
resource, including an `inout` argument or receiver. This enforces the existing
[resource leaf rule](../spec/12-resources.md): an ordinary wrapper around a resource
does not make that resource's linear fields independently transferable. The selected
whole resource remains legal, as do partial moves through ordinary aggregates, `Copy`
field access, and consuming patterns.

Inference extends its existing iterative place-type traversal to record strict
resource ancestors. It substitutes generic field types and uses the function's bounds
to classify the selected value. The linearity pass reads its already resolved types
for by-value transfers. Neither path evaluates the place again or creates another
linear expression owner. The traversal admits its owned path storage and retirement
before construction; controls interrupt every charge and poll with a work limit,
cancellation, or panic and verify complete inference rollback, including diagnostics.
Source controls cover explicit, named and method calls, a consuming collection builtin,
generic `Copy` bounds, nested ordinary wrappers and indexed resource ancestors.

This checker correction does not change runtime seating or writeback cleanup. The
later source-move and delivery stages must still preserve the original `Copy` field
inside its resource when an `inout` call fails, and subtract only actual ownership
transfers from failed-writeback plans. Step 3's representation comparison remains
bound to its earlier source revision; it cannot absorb this semantic change into its
equivalence claim.

## 2026-10-07: explicit operands, migration step 3

The representation checkpoint starts at completed step 2,
`2ed75b275cb8e7344e740628ac27cea442326488`. A place contains a local or capture
root and a path-pool index. An operand adds `Copy`, `Move`, or `Borrow`. Assignment,
load, store, path write, projection, path read, optional construction, and iteration
each use one instruction family; snapshot captures use the same operand.
Assignment remains distinct from load because only load follows a cell. Projection
and path read retain their explicit field/path arguments and existing whole-base
consumption behavior. Source partial moves and residue disposition belong to step 4.

Lowering reserves path zero as empty after emission. When the original first entry
is not empty, it inserts one leading empty entry and shifts every existing path
reference, including writebacks. Original entries, duplicate empties, unused entries,
and their order remain intact. The source-bound inverse removes only this proved
insertion. Structural verification rejects nonempty operand bases and modes or roots
outside each instruction's existing domain before initialization and place analysis.
The optimizer expresses its existing eligible strengthening through operand modes;
cleanup plans, resource masks, and writeback order retain step-2 semantics.

The external inverse has independently reviewed synthetic refusal controls for
unsupported modes, roots, nonempty bases, and pool domains. Changes to unused pool
entries or aligned metadata remain differences after normalization. Forward translation
of 714 retained successful primary corpus dumps followed by inversion reproduced
each original exactly, including three with a nonzero first empty entry. This tests
the serializer, not the candidate compiler; candidate corpus equality requires its
separate source-bound compilation and comparison.


The writing/commit evidence is composite: the verifier, memory and native filter
completed 299 passing tests and identified one hand-built native fixture whose
old dynamic path index zero needed translation to one. After that fixture-only
correction, it and the new snapshot refusal control passed together. The remaining
artifact and VM filter passed 39 tests. Documentation checks passed 50 tests across
claims, Core law, law, links, program, records and thesis. This does not replace the
candidate corpus comparison, measurements, independent review or full step-3 merge
checkpoint. Those results bind their separately retained candidate revision.
## 2026-10-07: canonical inout source facts

Each resolved call now records its `inout_sources`: parameter identities and `Copy`
or `Move` source modes in resolved parameter order. The vector is empty for calls
without inout parameters. `Copy` retains the original place during the call; `Move`
transfers its value. Defaults and ordinary value arguments add no entries.

Inference stages the actual place type and caller's lexical generic bounds in its
transactional append state. It resolves and classifies that type after constraints
settle, including constraints discovered after the call. Staging does not insert a
reference argument into `expr_tys` or `linear_exprs`: those maps would create a false
owned temporary. Place classification evaluates no value or index expression.
The pending types, bound snapshots and published call facts participate in controlled
copy, admission, retirement and rollback.

The linear writeback producer subtracts only `Move` destinations, restores only their
successful prefix and counts every inout parameter in failed-delivery ordinals.
`Copy` fields inside declared resources therefore leave complete original owners in
caller cleanup. Checked calls require an exact ordered source-fact set; inconsistent
facts fail with compiler invalidation. Existing source errors remain diagnostics:
the pipeline runs linear analysis only after name and type checking succeeds.

Source controls cover reordered arguments, defaults, UFCS and direct builtins,
map and list places, late collection inference and generic bounds inside nested
closures. Separate controls retain ordinary invalid-argument diagnostics and verify
that reference places create no expression owners. Transaction controls interrupt
staging, copying, publication and settlement at every measured charge, retirement
admission and poll with error, cancellation or panic, preserving the original call
and freezing usage after a sticky stop. Exact and one-under work and storage limits
exercise the same transaction; ordinary failure after publication rolls it back too.

This is a checker producer checkpoint. VM and tree-walker seating, delivery-plan
consumption and independent WIR-M validation still require the subsequent source-move
and failed-delivery stages. It does not repair runtime behavior by itself or change
step 3's earlier representation-only comparison.

## 2026-10-07: step-3 corpus and paired measurements

The representation candidate `f7e8da330f7e07dd7481d5d9b53cc8ac0ed10e77`
(tree `73fcb46859161ca1f5225b71ec00e868045840fe`) reproduces all 1,505
retained step-2 corpus outcomes: 868 compiled programs, 546 checker refusals,
87 syntax refusals, two existing project compile errors and two duplicate-module
loader refusals. The corpus includes the 1,201 primary entries, 145 actual
helper-assembled contexts, 141 additional surface fixtures and 18 project contexts.
All 868 complete compiled Programs invert exactly to the step-2 baseline, including
unused and duplicate pools, captures, writebacks, cleanups and aligned metadata.
Portable v1 bytes and refusals agree. Normalization removes only the recorded Arc
identity, unordered closure-map presentation and the reviewed operand translation,
using each pristine program's empty-path facts. This is `tested` representation
equivalence; the later nominal-ancestor and inout-source corrections are excluded
from this comparison.

Cost measurements use the same 1,201 primary entries on both sides. Instrumented
candidate outcomes, complete Programs and portable bytes also match the pristine
candidate directly, without the operand inverse. Each stage has 1,241 timed compile
invocations because portable artifact building recompiles successful inputs.

Static size totals also agree exactly. Each successfully compiled corpus entry
contributes its complete Program once, including builtin and default bodies.
Cleanup plans count interned pool records; drop entries count their contents.

| Compiled scope | Bodies | Instructions | Cleanup plans | Drop entries | Writeback groups / entries |
| --- | ---: | ---: | ---: | ---: | ---: |
| 714 primary Programs | 6,124 | 178,886 | 11,035 | 17,684 | 5,266 / 4,558 |
| All 868 Programs | 7,572 | 211,975 | 13,768 | 21,976 | 6,376 / 5,518 |

The retained `corpus-baseline/step3-static-totals.json` records the per-artifact
counts and verified hashes, SHA-256
`24ec5e30a02ad560cda2d349f41d452d045f0ec7e52f82cbf7ddc07e3e328953`.
Aggregation reads the original artifacts and does not rerun either compiler.

| Stage | Step-2 total ms | Step-3 total ms | Step-2 median microseconds | Step-3 median microseconds |
| --- | ---: | ---: | ---: | ---: |
| Lowering | 1601.719 | 1347.364 | 819.5 | 681.3 |
| First validator | 315.594 | 256.757 | 216.7 | 185.4 |
| Ownership pass | 2593.739 | 2280.868 | 694.5 | 560.5 |
| Second validator | 327.021 | 251.533 | 219.3 | 174.9 |

These are timer-only instrumented debug builds under host contention, including
probe overhead. They establish neither a release performance gate nor a speedup
guarantee. All 21,706 simultaneous sampled validator-state records are equal. The
largest payload snapshot contains 101 states, 641 containers, 607 cells and 20,668
estimated payload bytes. This estimate excludes allocator and BTree-node overhead
and intra-transfer or merge temporaries; empty-body and global-only programs have
no samples. It is neither resident memory nor total peak validator memory.

Seven committed memory workloads each ran in the VM and native backend, with
instrumentation enabled and disabled. All 28 variants succeeded with empty stderr
and equal outputs. Baseline and candidate static instruction counts, VM dispatch
totals, guest memory counters, native transition fields and differential dispositions
agree exactly; only the archive's literal source path differs. Untracked guest
counters and VM dispatch totals are zero. An independent archive-plus-patch audit
covers all 6,761 source files, including nested `target/tests.rs` files; the build
target is outside the source archive.

The task's retained `corpus-baseline/` records bind these results to their sources,
drivers, instrumented patch and binaries:

| Record | SHA-256 |
| --- | --- |
| Step-2 instrumentation results | `a7f00621bad5d6a9ee6c1040498ccabcfabdf9dad18568de49f4ad2ab1ba2be5` |
| Step-3 instrumentation results | `fc4e088d3b4473e0f857764d564ebd8783480a5b8329bac1d2153546adec5e43` |
| Paired measurements | `39ca48cab8236baa3f548888b840fb6fa9ead1be85f92a80f630ad709e4f33b9` |
| Runtime comparison | `ed59668d6b99514464b8602a007b8f3758b09a99f4e40b08ae0766a4336bacde` |

The step-2 merge checkpoint passed at `2ed75b275cb8e7344e740628ac27cea442326488`.
Its original Rust results are retained; after Python 3.12 refused packaging controls
that require the repository's pinned Python 3.13.7, only failed and unrun commands
resumed under that pinned interpreter. The composite receipt is
`wirm-step2-merge-composite.json`, SHA-256
`6f155786bf6bad81b46e97029ec4e06d5754507a9751c7b552813b1dc0c9aed7`.
The full step-3 merge checkpoint passed all nine commands at the frozen candidate:
formatting, default and stack-profile all-target Clippy, WebAssembly Clippy, the full
Rust suite, Python script tests, lane consistency, generated agent-reference checking
and the site check. The site checked 45 files with zero diagnostics. The receipt is
`wirm-step3-merge-check/manifest.json`, SHA-256
`57a0e79a8dfe4f5b58e36c45ec915e07778a733c4fe2514f6eeabd6668282b49`.
Source moves, pointwise classes and independent disposition and cleanup validation
remain the next required stages.

## 2026-10-07: Inserted instructions after successful return

Independent ownership validation of the unchanged
[resources fixture](../../examples/v0.2/resources.wzi) found a disagreement between
ADR-0147's insertion rule and the caller state after successful return. Against the
frozen step-4/5 producer patch `54cffc717a2f37e7660832d6eab872923c15c0cb0412e6accb91120e979b941e`,
`combine` calls `record` at instruction 15 and then releases a counted value at
instruction 16. The call restores the linear ledger `a` to register 2, but the inserted
release inherits the call's empty resume plan. `handoff` has the same disagreement at
instruction 15, with its restored ledger in register 1. The next original instruction
already carries the plan for the restored caller state in both cases.

This is a static rejection, not an observed runtime leak. The retained diagnostic is
`validator-try-scratch-source-diagnosis.log`. The independent validator derives live
owners from bytecode and refuses the missing ledger without an exception for the
fixture. Later borrowed-slot and scratch-liveness corrections expose the same failure.

[ADR-0152](../decisions/0152-inserted-instructions-use-continuation-ownership.md)
specifies the correction at migration step 5: inserted instructions use their
continuation target's plan. Dispatch resume plans, default evaluation and failed
writeback delivery keep their existing meanings. Historical migration-step-1 identity
measurements remain evidence of that step. The developmental controls below exercise
runtime cleanup; the accepted corpus, portable output and memory gates remain pending.


## 2026-10-07: source moves and physical cleanup boundaries in development

The step-4 consumer now emits selected `Load` operands with explicit paths and
modes. Parameter and capture declarations and aligned `result_ownership` facts
replace register-wide resource masks. Selected `Writeback.ownership` and
`TupleWrite` classes come from canonical checked types under the caller's lexical
bounds. These classifications remain trusted typed facts under ADR0145's stated
boundary; they are not independent source-type proofs.

A consuming nominal pattern uses an explicit whole-source decomposition with a
checked identity, arity and field-product declaration. Execution retags the existing
field heap into a structural tuple. Partial structural roots remain conservatively
Linear until canonical `Cleanup`, including a residue whose fields are all holes.
An extractor transfers only its selected value. Mutating iteration claims the exact
vacant index; abnormal cleanup removes that slot before an owning nominal close,
without scanning for Unit values or copying a composed slice window.

Sparse checker trap spans did not describe cancellation before every generated
instruction. Lowering now derives physical owner availability and constant holes
from entry declarations and emitted operations, retaining block-entry states and
replaying each block. Canonical plans anchor disposal and lexical order; their
omissions do not establish physical absence. Compiler-private acquisition events
distinguish a new source result or binding from relocation into an argument seat.
The derived instruction plans use the existing cleanup pool and unwind vector;
there is no runtime owner table. The independent validator does not use this
producer flow.

`Cleanup`, calls and displaced-map cleanup have explicit before-transfer active
plans and after-transfer resume plans. Call return plans describe each resolved
writeback prefix, including scalar ordinals. Exact index vacancies follow the same
transfer and restoration phases. Default bodies retain the caller's pending plan,
as ADR0147 requires. An exhaustive match's source-impossible fallback is terminal
instead of fabricating a Unit result that joins successful Linear arms.

Developmental controls test parameter binding prefixes, cancellation before a
binder after a call restores its `inout` owner, pending block results when internal
close fails, native entry and handback, and terminal fallback cleanup. The fourteen
plan controls pass, as do ten coupled source ownership controls, five argument
borrowing controls and four displaced-map controls. A broad library run reported
1,947 passing tests and seven failures; targeted corrections cover those failures,
including the native scalar overflow regression caused by the old match fallback.
These results are `tested` developmental evidence, not the completed step-4 gate.

The immutable, unqualified producer snapshot is retained externally as
`wirm-physical-flow-terminal-coupled.patch`, SHA-256
`829790ef6731ce218a72d6a4d3700f651f45d8a8cb73abd52cb81b91f1180333`,
with the complete tracked-source manifest SHA-256
`52bd10a0e8a8c2947974549aa3e64f02d8a4bd9bde92b264596f8355b7a90222`.
Independent source validation, portable fixture identity, full-corpus comparisons,
cost and memory counters, the frozen step-4 merge gate and step-5 qualification
remain required. No new held-row or public guarantee follows from this snapshot.


### Inserted continuation boundaries

The corrective ADR0152 integration makes an inserted straight-line `Release` use
the next original instruction's pre-operation plan, and a split-edge instruction
use its target's plan. This preserves restored `inout` destinations and a newly
published result after a successful call. The actual call still uses its distinct
post-transfer resume plan while delivery owns those values. No straight-line
instruction is inserted without an original continuation.

The memory module's seventeen controls pass. A runtime matrix reaches an actual
inserted `Release` with three Linear owners: a fresh result, or a result beside a
restored whole or partial `inout` destination. Both VM and native-enabled execution cover
normal completion, close failure, cancellation at that boundary, and fuel yield
followed by either resume or cancellation. Yield leaves the instruction and plan
unchanged; cancellation closes each owner once and preserves suppressed failures.
A separate control witnesses an eligible scalar native callee returning immediately
before that release. Native transition counters require an actual region and exclude
fallback or export during that return; both subsequent cancellation and fuel yield
retain the caller's continuation plan and close its three owners once. This does not
establish native eligibility for resource-returning signatures.
The independently authored validator's forty-four controls also pass against the
exact insertion source, including unchanged resource and prelude programs before
and after optimization and a mutation restoring the obsolete post-call plan.
These are developmental controls; corpus, memory, cost and full migration gates
still qualify the eventual frozen revision.

### Disposal and native terminal handback corrections

An existing `Release` now counts as a consuming use as well as a register definition
in optimizer liveness. Treating it only as a definition inserted a second disposal
immediately before it in the accepted mutating-iteration program. The independent
verifier rejects that duplicate; the producer correction preserves a single disposal.

The independent cleanup oracle no longer reads a callback scratch register before
cleanup. A close may initialize that register; an empty cleanup does not. Paired
controls preserve this distinction without inventing an initialized result.

Direct native calls can retain a terminal panic suffix that hands its frames back
to the VM. Eligibility admits a terminal `Panic`, or a `Str` and a chain of local
assignments ending in a panic of that message, with no other incoming edge along
the chain. Unsupported instructions still hand back before execution. A verified
scalar fixture replaces its literal panic builtin with the equivalent `Panic`
instruction and witnesses one native export containing four recursive frames.
The VM preserves the primary message and stack, and closes the caller's held
resource once. The unchanged Tree schema and seven native memory workload
assertions pass with this correction. These targeted controls are `tested`
developmental evidence; the combined corpus, portable and migration gates remain
required before this stage is complete.


## 2026-10-08: Copy inout backing reuse correction

Canonical Copy inout seating retained a second caller reference during every
list mutation, including named forwarding, and restored quadratic COW in the
unchanged 50,000-push acceptance tests. This is a runtime regression, rather
than a change to the checked Copy fact.

The walker strengthens physical seating to a transfer only for direct local
storage with constant field projections whose root is absent from the canonical
pre-call cleanup owners. Cells, captures and dynamic projections retain Copy
seating. A frame records whether its exact module/body is the registered close
function of its first parameter's nominal resource; close parameter zero is
excluded because the checker deliberately omits that already-closing owner from
pre-call cleanup. The VM's existing strengthening uses the same constant-field
domain while preserving its class, cell, borrow and cleanup guards. Checked
source modes, call ordering and the final all-destination preflight are unchanged.

Targeted paired VM/walker controls cover ordinary whole and field forwarding,
shared aliases, and nominal Copy fields on success, guest panic and secondary
close failure. A runtime counter control observes zero COW for unique ordinary
backing and actual detachment for shared aliases. Direct controls reject cells,
captures, dynamic projections, Linear VM roots and the close-owner exception.
These are developmental controls; final stage-four corpus, portable, cost and
merge qualification remain separate requirements.

## 2026-10-08: cleanup transfer evidence

Cleanup transfer is tested where the VM hands the owner to its close function.
The unchanged abandoned-Ledger memory fixture now supplies normal instruction
and injected-unwind controls: before guest close executes, the caller is vacant,
the close parameter has the original aggregate identity, and the transfer has
added no retain. The same controls exercise deliberately staged Cell storage;
this is a private runtime representation test, not admission of Linear captures.
Paired direct and Cell helper controls show that an ordinary read instead adds
one retain and leaves the source occupied.

The original whole-program retain total came from the 2026-08-29 cleanup fix.
Later explicit Linear source moves changed unrelated transfers: a successful
`try` now moves its resource payload and cleans the wrapper residue. Clean
`ac44534b` already reproduces six retains and one COW in the original fixture.
Removing only its List push gives five retains and no COW. The nominal Linear
Ledger must retain its complete Copy field during a possibly failing inout call,
so that mutation can require COW. These observations identify why the historical
ten-retain/no-COW proxy no longer isolates cleanup; they do not establish a new
whole-program counter target. The fixture and its balanced reclamation, zero-live
and unbudgeted-drain assertions remain unchanged. The seven-workload performance
gate and final migration qualification remain required.

An isolated read-for-take mutant of the actual VM helper fails all three new
controls: ordinary dispatch observes an extra retain, injected unwind observes
two, and the helper control observes one. The original helper bytes were restored
before ordinary qualification. This mutation evidence isolates the historical
regression without asserting an incidental whole-program retain count.

## 2026-10-09: fresh projection results

The corrected stage-4 pin `22f4fd77` passed the 1,505-input corpus comparison
and all 59 portable byte comparisons, but its retained runtime comparison
found 2,000 VM retains in `list_map_churn`, against 1,000 at both qualified
earlier checkpoints. Native execution still recorded 1,000. This is a failed
memory gate; concurrent compiler work makes its elapsed runtime unsuitable as
latency evidence.

The unchanged workload's map lookup moves its base into register 21, reads the
key with a Copy `ReadPath`, then explicitly releases the base. The borrowed
projection helper constructs an owned Option and previously cloned that fresh
wrapper when the remaining path was empty. The earlier last-use
`TakeReadPath` used the owning projection helper, which returned the wrapper
directly. The new explicit base/residue boundary exposed one unnecessary
wrapper retain per lookup, rather than a lost optimizer borrowing proof.

The VM now returns a freshly constructed Option or slice directly at a
terminal projection. It still copies a found map value and retains slice
backing storage where value semantics require sharing. Nonempty projection
tails, source aliases, and explicit base disposal are unchanged. Colocated
controls check present and missing keys, terminal slices, composed projections,
and failing composed projections with balanced temporary reclamation. Final
workload counters, corpus, cost, and migration qualification must bind the
subsequent integrated pin; this local correction does not qualify stage 4.


## 2026-10-09: complete native field paths

Native field selection now accepts complete constant-field paths in Copy, Borrow
and Move modes. JIT-module-owned read-only indices keep path storage alive without
path-sized regional stack slots. Value-owned iterative traversal validates the
whole path before transfer and preserves shared suffix copies. Packed source
metadata is synchronized before selection and sharing tags are refreshed after
publication. A borrowed source cannot overwrite its own backing owner; the
reverse destination case remains supported.

The committed native correction `d99be97c` retains distinct V1 and V2 source evidence.
Eleven focused controls cover modes, residues, deep paths, repeated fallback,
dirty packed metadata and directional aliases. The V1 native agreement family
passed all 17 tests, including the formerly failing nested constructor; the scoped
library gate covers 259 tests. Two unchanged VM counter tests still fail and
require separate correction. These results do not qualify the integrated stage.

The failed `22f4fd77` runtime comparison above remains historical evidence; only
a new source-bound integrated run can close it. Full corpus, portable roundtrip,
seven-workload counters, cost and merge gates remain required before stage 4
acceptance. Independent stage 5 and the [compiler scale qualification](compiler-owned-spine-2026-10-02.md#2026-10-09-dependency-discovery-selects-only-consumed-children)
remain open.

## 2026-10-09: native projection fallback uses the owning slot

VM projection fallback moves the native representation at the actual owning slot into
its guest representation before applying the existing projection resolver. Borrowed
slots retain their owner indices; the helper follows both whole-value and selected-place
borrow links. Whole-value empty validation remains lazy, and a stored selected-place
prefix is composed before the empty-path check.

The unchanged nested-aggregate fixture previously recorded two native retains and seven
releases against one VM retain and six releases. The extra pair came from cloning the
whole aggregate before copying its selected List. The selected List Copy still retains
its backing once. A paired staged witness reached that operation before and after the
correction. At `b59a645b`, the unchanged Tree and
integer-map counter tests pass without fixture or expected-counter changes. Earlier
failed runs remain retained.

The controls preserve borrow chains and composed selected-place prefixes, keep their
owner opaque during actual native import, and read the same selection after export.
They cover present and missing map keys, source preservation after a failed composed
projection, and balanced retirement of temporary payloads. A compact integer map
exported by actual native execution is tested both uniquely owned and with a real
alias: projection adds no retain; unique conversion adds no copy-on-write allocation;
shared conversion makes the required copy while preserving the alias's contents.
Both paths return live allocation counts to their captured initial baseline. Separate Guest Map controls
preserve shared heap identity and the existing mutation behavior.

Format, strict Clippy, 45 VM execution tests, and all 102 unchanged VM integration tests
pass at that checkpoint. These are tested controls for the projection boundary. Full
stage-4, stage-5, and compiler scale qualification remain open.

## 2026-10-09: source-move qualification and validator adoption

Migration step 4 is qualified at `85b0db6d`: the classified corpus, portable-v1
identities, seven-workload counter comparison, paired costs and clean nine-command
integration gate pass. The [oracle record](semantic-oracles-2026-09-05.md#2026-10-09-qualified-source-move-migration-costs)
owns the new base/after cost table and its instrumentation limits. Earlier failed
gates and corrective checkpoints remain historical evidence.

The independent ownership validator is adopted for migration step 5. It derives
live owners, moved paths, index vacancies and call-delivery state from explicit
operands before and after optimization; it does not infer transfers from the
cleanup plans it checks. Pointwise ownership classes remain trusted typed facts,
and cleanup order remains separately tested by ordered runtime traces. Its
focused source controls are `tested`: format, compiler checking and all 145 validator
tests pass, including 53 independent ownership controls and real source Move-to-Copy,
`combine` omission and stale post-call resume refusals. The source bytes were unchanged
during those checks. Final integrated corpus, runtime, cost, remaining negative
controls and full-gate qualification are still pending. Compiler scale remains a separate
qualification in [the compiler record](compiler-owned-spine-2026-10-02.md).

## 2026-10-09: corpus findings after validator adoption

The complete 1,505-context corpus run at `d4d06386` failed. It compiled 845 contexts,
against 868 at the qualified step-4 revision: 15 new ownership-class refusals, four
cleanup-claim refusals and four disposal refusals. The 59 emitted portable artifacts
retained their bytes, but that observation does not qualify the failed corpus run.
The failed receipt and original sources remain retained.

An 18-source regression table now inspects actual lowering and optimized programs.
It exposed four producer or control-flow distinctions: whole capture loads must retain
their declared classes; string and callable results must replace stale register hints;
interpolation reads its inputs and therefore needs explicit disposal of conservative
generic owners; and the canonical `exit` builtin has no normal continuation. A
`CallDefault` keeps supplied arguments in its active pending plan while the default
runs. Its caller has not reached the ordinary call's transfer/resume phase.

Payload-free enum variants retain their typed ownership class. Forcing every
`VariantRef` to counted made generic `Some` and `None` branches disagree at a join;
the source correction preserves their common conservative linear class. At the
subsequent dirty checkpoint, compiler checking and 151 focused verifier tests pass,
including paired malformed controls. Fifteen compiler tests pass; the regression table
still refuses ten interface sources and one invalid resource-capture source, each
before and after optimization. These results are `tested` local controls, not final
step-5 qualification.

[ADR-0153](../decisions/0153-dictionary-calls-declare-their-erased-ownership-abi.md)
specifies the explicit erased signature needed at interface dispatch. The separate
capture finding is an admission bug under the existing
[resource rule](../spec/12-resources.md): the delayed-place fixture captured a resource
through `inout`, bypassing the old use-site check. Its correction must retain that exact
source as a rejection fixture and preserve the delayed `note(&h, try maybe(b))` runtime
control through a lawful named `inout` function. This is a changed source association,
not evidence that the original source still compiles. Neither correction waives the
original portable, runtime, cost or integration gates.

The capture correction now checks a closure's declared captures at creation, before
entering its body. It rejects the original resource-capturing source once, including
captures used only through `inout`, while preserving the existing spawned-task
diagnostic. The exact original bytes remain a negative fixture. The named-function
counterpart passes the unchanged delayed-place output assertions. All 39 linearity
tests pass, including budget refusal, cancellation and panic without partial publication.

The regression table now includes three original composed resource contexts, for 21
sources. One exposed the same non-returning distinction for the canonical `panic`
builtin: its phantom normal continuation produced an ownership-class refusal before
the program could run. Treating both `panic` and `exit` as terminating calls preserves
their active cleanup obligations. All 152 verifier tests and the original cleanup-order
runtime test pass; all three composed contexts validate before and after optimization.
The table still refuses ten interface contexts in both phases. These source-bound
results close the local capture and terminating-call findings; dictionary dispatch and
final migration qualification remain pending.

## 2026-10-09: erased dictionary call controls

Dictionary calls now carry the single concrete target and canonical erased parameter
declarations specified by [ADR-0153](../decisions/0153-dictionary-calls-declare-their-erased-ownership-abi.md).
The producer substitutes the formal interface requirement in its lexical witness
context, including closures and default bodies. It retains conservative caller
ownership until transfer. The validator checks that declared boundary independently
of the concrete body's parameter classes; ordinary direct-call compatibility stays
strict. Native execution, VM dispatch, initialization, borrowing and bytecode views
resolve the same target. Portable v1 refuses the explicit dictionary callee.

All 21 sources in the retained regression table now validate before and after
optimization. The real resource-conformance control also checks scalar, counted and
nominal linear implementations through generic `inout` dispatch. Its compiler and
runtime controls pass, including restored values, panic, a suppressed close failure,
guest-depth refusal, and cancellation immediately before and after dictionary transfer
on both applicable backends. Malformed declarations, linear copies and stale return
plans remain refusals. These focused controls and strict Clippy are `tested`; the full
1,505-context comparison, portable identities, seven-workload counters, measured
declaration-pool costs and integration gate are still pending at the corrected source.

Two existing writeback tests deliberately install an empty return plan while the caller
still owns resources. They now require the independent validator's precise refusal
before retaining their original private runtime fault-injection observations. A third
case uses a distinct plan index with the same valid ownership claims, proving the
runtime selects the declared return plan while preserving caller cleanup. The original
normal controls and malformed-plan cleanup observations remain intact.

The broader commit check exposed stale empty unwind plans in the independent
ownership oracle's four generated cleanup cases. Their fixture metadata now names
the raw parameters, then the acquired local owners, and an empty continuation after
cleanup takes ownership. The oracle passes full validation before and after the
ownership pass with its original instructions, independent expected values and
reverse cleanup order unchanged. This is a `tested` fixture correction; the broader
commit and final qualification gates remain pending.

The subsequent integration run found that whole capture loads lost their checked
scalar hints while acquiring the correct ownership class. This disabled native
starts for child closures capturing an integer. Capture loads now preserve both
facts. The compiler regression checks the scalar capture before and after ownership
optimization, and all 35 unchanged concurrency tests pass, including native child
starts, guest-depth refusal and bounded deferred cleanup. These are `tested` local
controls; the corrected full commit gate and final migration qualification remain
pending.

## 2026-10-09: corrected stage-5 evidence

The independent validator is `implemented` and its coupled source and bytecode
controls are `tested` at `bfb8a059`. It derives live owners, moved paths, vacancies,
call transfer and ordered delivery states from explicit operations before and after
optimization. Pending defaults retain caller-owned arguments; each failed writeback
plan describes its restored prefix. Inserted instructions use their continuation
state. Dictionary declarations preserve the canonical erased formal signature and
single target without relaxing ordinary direct calls. Pointwise classes remain
trusted declarations, and cleanup order remains a separate ordered-trace expectation.

The corrected corpus, portable codec, memory counters, declaration inventory and
paired compiler costs are recorded in
[the canonical semantic-oracle appendix](semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs).
This final record closes the current migration handoffs above; their dated failed
runs and prior pending checkpoints remain historical. Original capture refusals and
lawful counterparts retain distinct source identities. The documented revision's
integration outcome is recorded separately from the measured source pin. Neither
the finite validator controls nor the passing differential claims a general theorem;
wider semantic-oracle and native-translation work remains open.
