# Program-owned abnormal-exit plans, 2026-09-22

Lifecycle: implementation record.

This record retains the evidence that ADR-0145 migration step 1, as amended by
[ADR-0147](../decisions/0147-an-abnormal-exit-plan-follows-the-frame.md), landed as a
behavior-preserving representation change on base `61e2335`: every VM instruction names its
abnormal-exit plan in program data, every `inout` writeback names its return plan, the
runtime's span-keyed lookup into the checker's `unwind_drops` and `Body.pending_call_drops`
are gone, and the `unwinding` argument of the validator and the ownership pass is removed.
An abnormal-exit plan is the ordered list of owners a frame closes when it leaves an
instruction by a trap, a panic, a resource limit or a cancellation; the change moves where
the runtime finds that list, not what the list says. The ADRs remain law; this page is
evidence and its dated caveats.

## What the program states now

`Program.cleanups` is a table of interned `CleanupPlan { entries, kind }` values
([`vm/code.rs`](../../crates/wizc/src/vm/code.rs)). A scope plan runs its entries as listed.
A pending-call plan belongs to an instruction that holds argument owners it has already
taken; it names a resume plan, the scope plan that applies once the owners have left the
frame. Entry zero is the empty scope plan and every fresh frame starts on it. `Body.unwind`
names one plan per instruction, and each `Writeback` carries `return_plan`, the scope plan
the caller runs when writing that parameter back fails after the callee returned.

Lowering gives every instruction the checker's unwind plan at its span, or entry zero when
the checker names none; an argument seat, `CallDefault` or `Call` gets a pending-call plan
whose resume plan is that scope plan; a writeback's return plan is the scope plan at its
place span, byte for byte the plan the base looked up by that span. The compiler interns
plans through a hash map and memoizes each body's scope plan by span, so an emit costs one
lookup where the base's `intern_cleanup` scanned the plan table. The one `Call` the base
emitted without a pending plan, the `Range` constructor in
[`vm/compile/expr.rs`](../../crates/wizc/src/vm/compile/expr.rs), now names the scope plan
of its span; a scope plan is its own resume plan, so that instruction runs the same plan
before and after dispatch, which is what the base's span lookup ran.

The runtime keeps one plan and one list of taken argument owners per frame
([`vm/exec.rs`](../../crates/wizc/src/vm/exec.rs)). The plan is set to `Body.unwind` at the
instruction when it starts and the frame is not delivering a result, before the fuel
checkpoint, so a cancellation there sees the instruction's plan; to the resume plan when a
`Call` dispatches or the frame enters native code; to the writeback's return plan when
writing a parameter back fails; when native code hands frames back, to `Body.unwind` at the
active frame's instruction and to the resume plan of each retained caller's `Call`; a native
child root entered past its first instruction takes the resume plan of the instruction it
resumes at. `CallDefault` keeps its pending-call plan while the default body runs. An
abnormal exit runs the taken owners newest first, then the current plan's entries; a frame
whose first instruction has not started runs its parameters, as before. The panic keeps its
site for diagnostics and for the close calls cleanup makes.

The ownership pass ([`vm/memory.rs`](../../crates/wizc/src/vm/memory.rs)) computes the
registers a body's plans own from the program: the entries of every instruction's plan, of
each pending-call plan's resume plan, and of each writeback's return plan. A `Release`
inserted after an instruction takes the next instruction's plan when that is a pending-call
plan, otherwise the resume plan of the instruction it follows; a `Release` or `Jump` on a
split branch edge takes the target's plan when pending, otherwise the resume plan of the
branch. The validator's seven new refusals are listed in the
[oracle record](semantic-oracles-2026-09-05.md#program-owned-abnormal-exit-plans-2026-09-22).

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
are recorded so the next probe can be read against this one.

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
a hash of the program's sources and a hash of its content, so two sides agree exactly when
they produce the same file names. The base ran from a clean extraction of `61e2335` with
only the hook applied (2,812 passed, 0 failed, 3 ignored). The change ran twice: on the
probe branch, and again with the hook applied uncommitted on the final code of
`lane/wirm-plans` after the span memo landed, with the same result.

| Measure | Base | Change |
| --- | ---: | ---: |
| distinct source keys compiled by the suite | 2,536 | 2,546 |
| distinct dump contents | 2,499 | 2,509 |
| source keys with identical dumps on both sides | 2,498 | 2,498 |
| source keys whose dumps differ | 0 | 0 |
| source keys seen on one side only, whose content the other side also compiled | 38 | 38 |
| dump contents with no counterpart on the other side | 0 | 10 |

The ten contents with no base counterpart are the ten fixture programs this change adds
under `guest_depth_vm/`, which did not exist at the base. Every program the base compiles
is compiled identically at the change: same code, same spans, same plan at every
instruction including every inserted `Release` and edge `Jump`, same post-dispatch plan at
every `Call`, same return plan at every writeback, and the same plan-owned register set.
Of the 16,476 writebacks in the 2,509 distinct change programs, 2,517 have a return plan
that differs from the call's resume plan (ADR-0147 counted 18,747 and 2,886 on its own
suite); each is the base's writeback-place plan, retained as ADR-0147 requires.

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
sides the count after a pending instruction equals the sum of the two after-`Call` rows. The
ADR-0147 baseline named 25,944 releases after a `Call` whose next instruction is not
pending, 18,643 releases before a pending instruction and 21 pending edge targets. That
probe's counting rule is not retained, so the first two are compared by magnitude only; the
21 pending edge targets are reproduced exactly.

## Abnormal-exit tests

[`vm/exec/depth_tests/plans.rs`](../../crates/wizc/src/vm/exec/depth_tests/plans.rs) stages
each transition on real bytecode, asserts the frame's plan at the exit, runs the unwind, and
runs the same program to a normal exit, on both backends where the program is eligible:

- a trap at a pending `Call` before dispatch with a taken owner, invalidating the second
  `inout` place after the first was taken (`taken-owner-trap-01`, and `-02` with a seated
  value argument between the taken owner and the scope owners);
- a callee failure after dispatch, by value and through an `inout` place
  (`callee-failure-after-dispatch-01`, `-02`);
- a `CallDefault` body failure and a `CallDefault` body that succeeds, on the two default
  fixtures [`tests/call_depth_defaults.rs`](../../crates/wizc/tests/call_depth_defaults.rs)
  already runs end to end, with the caller's pending-call plan asserted while the default
  runs;
- a writeback that fails after return, with the caller's plan asserted equal to the
  writeback's return plan at the delivery, beside the retained
  `a_failed_writeback_retains_callee_depth_through_owned_return_cleanup`;
- cancellation at an inserted `Release` after a `Call` and at one before a pending seat
  (`release-cancellation-01`, `-02`);
- a native trap and a native resource limit handed back to the VM, with the retained
  callers' plans asserted equal to the resume plans of their calls
  (`native-trap-handback-01`, `-02`, `native-limit-handback-01`, `-02`).

The fixtures live under
[`guest_depth_vm/`](../../crates/wizc/tests/fixtures/embedded/programs/guest_depth_vm/).

## Negative controls

Each control was applied alone and uncommitted on the probe branch; the VM library tests
and the `vm`, `resources`, `differential`, `concurrency`, `termination` and four
`call_depth` integration suites were then run unchanged.

- **A `Call`'s resume plan pointed at its pending-call plan.** Applied literally (the
  pending-call plan resumes with itself), the validator refuses every program with a call
  before it runs: `a resume plan is a scope plan`, reported at the first pending
  instruction of the first fixture (body 1, instruction 4). Applied as the nearest
  admissible variant (a scope plan with the pending-call entries, so the caller closes its
  argument window after dispatch), ten unchanged tests fail: the runtime's `an initialized
  slot is materialized` assertion in
  `refused_transferred_arguments_close_without_copyout_or_body_effects`,
  `cleanup_is_exempt_while_explicit_close_and_helpers_count`,
  `resource_ownership_crosses_the_call_boundary_before_admission_and_entry_fuel`,
  `cancellation_distinguishes_context_order_from_transferred_parameter_order`,
  `a_call_depth_panic_closes_transferred_arguments`,
  `a_trapping_value_builtin_closes_linear_arguments` and
  `value_builtin_cleanup_preserves_primary_and_pending_result`, and the plan assertions in
  `defaults_and_named_arguments_keep_source_acquisition_order`,
  `a_callee_failure_after_dispatch_runs_the_callers_resume_plan` and
  `cancellation_at_an_inserted_release_runs_the_realigned_plan`.
- **A writeback's return plan pointed at the call's resume plan.** No unchanged test fails.
  The return plan is consulted only when a writeback fails after its callee returned, and
  the one test that reaches that exit, `return-delivery-01`, has a place plan equal to the
  call's resume plan. The bytecode probe catches the control: 2,517 writeback return plans
  differ from the base. The experiment below records what the retained place plan does
  where it differs.
- **An inserted `Release` given the plan of the instruction before it.** The validator
  refuses every program in which a `Release` follows a `Call`: the release then names the
  pending-call plan whose window registers the call consumed, and the initialization
  analysis reports `a register read is definitely initialized` (body 4, instruction 15 of
  the first fixture). Forty-one unchanged tests fail, among them `value_semantics_agree`,
  `existing_checked_programs_preserve_structural_contracts`, every depth test and the
  compile tests.

## A retained place plan that names a consumed temporary

ADR-0147 keeps each writeback's return plan equal to the base's writeback-place plan and
defers the question of whether it is right to ADR-0145 section 8. The 2,517 writebacks
whose place plan differs from the call's resume plan all have the same shape in the dumps:
the place plan names one extra register, the temporary of a by-value argument evaluated
before the `inout` place. That temporary is moved into the argument window before the
call dispatches and consumed by the callee, so at the time the return plan runs it is
uninitialized. A temporary experiment, identical on the scratch copy of the base and on
the change, wrote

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
(`vm/exec.rs`, `materialize`). No test in the suite reaches this exit; the plan-identity
probe confirms the change runs the same plan the base runs. This is the case ADR-0147's
revisit clause names, "a writeback return plan disagrees with the post-call state", now
with a reproduction: it belongs to the step-5 decision on return plans, and a superseding
record decides whether return plans become the call's resume plans. The experiment source
is retained beside the probe outputs; it is not a committed test, because a test that
asserts an internal assertion is not a test of a decided behavior.

## Lowering time on the corpus

A temporary harness, not committed, compiled the 18 programs under `examples/v0.1`,
`examples/v0.2` and `examples/v0.3` that check without errors, 50 rounds per sample and
five samples, in the release profile, on the same machine as the retained memory gate and
while three other agents were building. Median time per round, all 18 programs:

| Tree | Samples | Median |
| --- | --- | ---: |
| base `61e2335` | 9.11, 9.12, 9.35, 9.43, 9.57 ms | 9.35 ms |
| change before the span memo (`c8526a4`) | 9.70, 10.02, 10.33, 10.37, 11.24 ms | 10.33 ms |
| change with the span memo (`5c719df`) | 9.17, 9.18, 9.28, 9.73, 10.04 ms | 9.28 ms |

Without the memo, `emit` rebuilt and hashed the span's plan for every instruction, which
the base did only at seats and calls; the memo restores the base's cost within the noise of
this measurement. These are single-machine, shared-load numbers and not a general claim.

## Retained outputs

The probe branch `probe/wirm-plans` holds the probe code (`f0c568a`, `4cab460`) and is not
merged. The probe outputs, the base-side hook as a patch against the clean extraction, the
control logs, the experiment sources and the timing logs were retained under the
worktree's `target/probe/` at the time of writing; that directory is build output and not
part of the repository, so this record carries the counts.

## Limits

- The probes establish identity with the base for the abnormal exits and the programs the
  suite reaches; they are not a proof over all programs.
- The realignment counters are compared with the ADR-0147 baseline by magnitude, because
  that probe's counting rule is not retained; the identity between base and change is exact.
- The tree walker keeps its span-keyed lookup, per ADR-0147.
- Control (b) is unobserved by the unchanged suite. That is a coverage fact about failed
  writebacks after return, recorded above with its cause, not evidence that either plan is
  right.
