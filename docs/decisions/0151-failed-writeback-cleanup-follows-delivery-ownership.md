# ADR-0151: Failed writeback cleanup follows delivery ownership

- Status: accepted
- Date: 2026-10-07
- Amends: [ADR-0147](0147-an-abnormal-exit-plan-follows-the-frame.md), the writeback return-plan contents preserved at migration step 1 and section 8's return-plan validation state, at ADR-0145 step 5
- Extends: [ADR-0082](0082-linearity-is-structural.md), the existing unwind protocol at failed return delivery
- Reaffirms: [ADR-0145](0145-wir-m-states-every-move.md), independent validation of ownership and cleanup from bytecode

## Problem

A writeback-place plan describes the caller while its arguments are being evaluated.
It can name an argument temporary that the callee has consumed by the time a writeback
fails. The [retained reproduction](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#a-retained-place-plan-that-names-a-consumed-temporary)
observes exactly this: the return plan is `[3, 0]`, the call's resume plan is `[0]`,
and register 3 is uninitialized when the VM tries to clean it. Both historical trees
reach the materialization assertion. This fires ADR-0147's explicit revisit condition.

The current VM also orders writebacks by their written arguments, while the tree
walker orders them by resolved parameters. Core's call rule says left-to-right but
does not identify that order after named arguments are resolved. A failed delivery
can expose which earlier destinations were restored, so the order must be one contract.

## Program

The accepted [return-delivery fixture](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/guest_depth_vm/a_failed_writeback_retains_callee_depth_through_owned_return_cleanup-01.wzi)
exercises a failed `inout` writeback, and [resources.wzi](../../examples/v0.2/resources.wzi)
requires structural cleanup on every exit. The change preserves their ownership law.

The retained reproduction calls `take(Marker(name: "supplied"), &values[0])` and
invalidates `values` while the callee runs. The supplied marker has transferred, the
final borrowed marker cannot be put back, and caller cleanup must not revisit the
supplied temporary. Its valid-destination counterpart returns normally.

A second acceptance shape reverses two named `inout` arguments. Their expressions
still evaluate in written order. Delivery of the first parameter succeeds and delivery
of the second fails; the first destination belongs to the caller again and the second
final parameter remains owned by delivery cleanup. Whole destinations and partial
paths both exercise this distinction.

## Decision

**A failed writeback selects caller cleanup for the ownership state at that delivery
point: after argument transfer and only the preceding successful writebacks. The
writeback list, its transfers and its deliveries follow resolved parameter order;
source expressions and destination paths retain their written evaluation order.
Delivery owns the failed and remaining final parameters and the unpublished result,
cleans them under the existing unwind protocol, then unwinds the caller. The caller's
plan contains exactly its live linear owners and moved paths, preserving acquisition
identity and executing in reverse acquisition order. Both backends use the same
checker-produced ownership facts, and the diagnostic retains the failed place span.**

A successful refill does not create a new lexical owner. Transferred argument
temporaries and delivery-owned values never appear in caller cleanup. A return plan
may equal its call's resume plan only when the ownership states are equal.

The checker records return-drop facts per call and failed-writeback ordinal, including
non-linear `inout` parameters in the ordinal count. These facts participate in admission,
retirement and definition-result rebinding like every other owned semantic field.
WIR-M retains its program-owned return-plan entry. Its independent validator derives
the delivery state from operand modes, declarations and ordered writebacks instead of
trusting that plan. The tree walker selects the same state through its own execution
representation. Neither backend calls the other's execution machinery.

## Rejected

- **Keep the argument-place plan.** The retained reproduction shows that it names an
  owner that transferred before the return.
- **Use the resume plan for every writeback.** This does not establish the state after
  earlier writebacks restored whole owners or partial paths.
- **Ignore uninitialized entries during cleanup.** This hides invalid plans and cannot
  discharge an omitted resource obligation.
- **Leave writeback order backend-specific.** A later failure exposes earlier restored
  destinations and therefore changes observable cleanup.

## Interactions

- **Memory:** caller and delivery owners are disjoint; restored destinations retain their
  acquisition identity and cleanup remains exactly once.
- **Effects and authority:** cleanup retains its existing inferred effects and grants.
  No authority or new capability is introduced.
- **Concurrency:** delivery cleanup keeps existing cancellation shielding, suspension,
  primary-failure precedence and guest-depth obligations.
- **Tooling:** the failure reports the destination span; ownership selection does not
  rewrite the diagnostic site.
- **Native and component boundaries:** native handback preserves the same frame ownership;
  portable v1 bytes and foreign-boundary contracts are unchanged.
- **Self-hosting:** uses the same call and cleanup contract.

## Migration status

Greenfield incubation under ADR-0126. This is the explicit corrective stage at
ADR-0145 step 5, after step 3's behavior-preserving representation roundtrip. It changes
no source spelling and does not rewrite the historical step-1 identity evidence.
The accepted contract is `specified` until its implementation and controls are retained
in the [WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md). Acceptance is part of the
three-stream implementation authorized on 2026-10-07, with the corrective design
independently reviewed under delegated oversight.

## Acceptance

ADR-0145 step 5 delivers these executable controls on both applicable backends:

- The retained stale-temporary reproduction yields the designed failure and closes
  each owner once, beside a successful writeback.
- Multiple `inout` arguments restore an earlier whole destination or partial path before
  a later delivery fails. Remaining finals close in reverse parameter order, followed
  by the pending result, then caller owners in reverse acquisition order.
- Reversed named arguments preserve written expression evaluation and resolved-parameter
  transfer and delivery order, on successful and failed deliveries.
- Named and builtin writeback failures select their declared delivery state. Cleanup
  failure and cancellation preserve primary failure, shielding and guest-depth accounting.
- Independent validation refuses a consumed argument temporary, an omitted restored
  owner and an included delivery-owned value, before and after optimization, beside valid
  bytecode. Isolated controls restoring stale selection fail unchanged tests.
- The portable-v1 identity, accepted corpus, backend agreement, cost measurements and
  memory-counter conditions of ADR-0145 still hold.

## Rationale

Ownership at the failed delivery is the information needed to unwind it. The caller
already has a different ownership state before dispatch and after dispatch; earlier
successful writebacks can change it again. Recording those states extends the existing
plan mechanism and lets independent dataflow check the producer's claim. It fixes the
observed stale owner without assuming that all deliveries have one identical state.

## Revisit if

A call gains another ownership-transfer stage, or an admitted program has a delivery
state the ordered writeback model cannot express. Either requires concrete execution
or independent-dataflow evidence before another representation change.
