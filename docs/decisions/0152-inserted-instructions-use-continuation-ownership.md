# ADR-0152: Inserted instructions use continuation ownership

- Status: accepted; implemented and tested at ADR-0145 step 5
- Date: 2026-10-07
- Amends: [ADR-0147](0147-an-abnormal-exit-plan-follows-the-frame.md) section 7, only the ownership-pass insertion paragraph, at ADR-0145 step 5
- Reaffirms: [ADR-0145](0145-wir-m-states-every-move.md) independent ownership validation, [ADR-0151](0151-failed-writeback-cleanup-follows-delivery-ownership.md) ordered delivery and caller ownership, and [ADR-0082](0082-linearity-is-structural.md) cleanup
- Preserves: ADR-0147 migration step 1 and its historical identity evidence

## Problem

ADR-0147 gives an inserted Release the preceding instruction's resume plan unless the next instruction has a pending-call plan. A call's resume plan describes its caller after argument transfer, while its callee runs. Successful return can restore inout destinations and publish a new linear result. The next instruction's scope plan can therefore differ from that resume plan. Cancellation at the inserted Release needs the returned state.

This is a concrete independent-validation failure, not an observed runtime leak. The unchanged [resources fixture](../../examples/v0.2/resources.wzi) compiles through source checking against frozen producer patch `54cffc717a2f37e7660832d6eab872923c15c0cb0412e6accb91120e979b941e`; the independent bytecode analysis then refuses its emitted plan. The retained diagnostic is `validator-try-scratch-source-diagnosis.log`; [the WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-07-inserted-instructions-after-successful-return) records its exact ownership disagreement.

## Program

In that snapshot, `combine` has the following instructions:

| Position | Instruction | Ownership phase and caller state |
| --- | --- | --- |
| 15 | Call register 12, record, arguments starting at 13, two parameters, writeback group 18 | After dispatch, while the callee runs (resume): `a` has transferred; its final value belongs to the callee |
| 16 | inserted Release register 12 | Before this instruction, after successful return: `a` has been restored to register 2 |
| 17 | Load register 13, copy second | `a` remains in register 2 |

At position 16 the active scope plan is empty, inherited from the preceding call's resume plan. Independent state has exactly one linear caller owner, register 2. `handoff` has the same failure at position 15: its inserted Release uses an empty plan although its ledger is restored in register 1. The fixture source has not been edited to expose either failure.

A call returning a new resource can create the same distinction even without writebacks. Its unpublished result belongs to delivery; after successful publication it belongs to the caller. That case is a required paired control, not yet established by the retained failure above.

## Decision

**An instruction inserted at a normal continuation uses the plan of the instruction that continuation enters.** This changes only ADR-0147's insertion paragraph, at ADR-0145 step 5:

> The ownership pass keeps Body.unwind aligned through insertion. A Release inserted before the next original instruction takes that next instruction's plan, whether it is a scope plan or a pending-call plan. Every Release or Jump inserted on a branch edge takes the edge target's plan. A chain of inserted instructions at the same continuation uses that plan. The pass does not insert a fallthrough continuation after a terminating instruction.

The plan describes the ownership state before the inserted instruction executes. Release disposes only a non-linear payload, so it does not remove a linear cleanup obligation. Jump transfers no payload. Their plans must still pass independent validation against the actual bytecode state, including moved paths and exact vacancies.

A pending-call resume plan keeps its existing meaning: caller ownership after seating and transfer, before return delivery. Successful restoration and result publication do not rewrite that plan. Failed delivery still selects the per-ordinal caller return plan required by ADR-0151, after only the preceding successful writebacks. No delivery-owned final or unpublished result becomes a caller cleanup entry.

No source rule, instruction count, fuel checkpoint, acquisition identity, cleanup order, callback, or authority grant changes. The backend records and reads existing program-owned plans; runtime unwind does not infer a plan by deleting arguments or adding results.

## Rejected

- **Keep the preceding resume plan after successful return.** The retained resources fixture shows that it omits the restored ledger.
- **Add restored roots or the result to every resume plan.** Those values are absent or delivery-owned while the callee runs. Failure before successful return would name owners the caller does not hold.
- **Always use a writeback return plan.** A failed-delivery prefix and a fully successful call have different ownership states. Calls without writebacks can also publish linear results.
- **Ignore missing or absent cleanup entries.** That conceals an invalid ownership claim and cannot supply omitted resource cleanup.
- **Infer post-call ownership in the runtime.** ADR-0145 requires explicit program data and independent validation.

## Interactions

Memory retains the existing counted-frame retirement rule. Release eligibility, operand modes and memory counters remain governed by ADR-0145; this amendment changes the plan attached to an already inserted instruction. Ordered cleanup, inferred effects and launch authority remain unchanged. Native entry and handback must select the plan for the actual returned frame state, using the same insertion rule; this amendment does not change the existing handback protocol. Portable v1 output remains unchanged and must be compared.

## Migration status

This corrective decision is **implemented** and **tested** for ADR-0145 step 5. Coupled continuation controls and the corrected corpus, portable, runtime-counter and measured-cost evidence are retained in [the final WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-09-corrected-stage-5-evidence). ADR-0147 step 1 remains a behavior-preserving historical representation step: its bytecode, lookup comparison, 38,107 lookups, 8,233 nonempty plans, 184 entry-parameter exits and realignment counts remain retained evidence of that step. They are not rewritten as evidence of the corrected step-5 rule.

## Acceptance

- Unchanged resources.wzi compiles through both independent validation points. combine and handoff have exact restored-ledger claims at their inserted Releases. Their ordinary successful executions preserve output and cleanup order.
- A retained caller resource, a successfully restored whole inout destination, a restored partial destination and a newly published linear result each remain in the caller's exact plan at an inserted Release. Include a Counted argument or callable release immediately after the call, plus a no-release counterpart.
- Cancellation at the actual inserted Release disposes each caller owner exactly once. Fuel exhaustion yields with the owners intact; resuming preserves them, while cancellation at that checkpoint disposes them under the same plan. Cancellation before dispatch and a callee trap use the existing pre-transfer or resume state. Include cleanup failure precedence and existing shielding/guest-depth controls where a close callback can fail.
- Multiple named inout parameters preserve written evaluation and resolved-parameter transfer/delivery. A failed later writeback retains only the restored prefix; full success includes all restored destinations and the published result. Finals and pending results remain delivery-owned until publication, as ADR-0151 requires.
- CallDefault retains seated argument owners during default evaluation. A successful default that produces a linear value adds it only after publication. Pair normal return with default failure and cancellation.
- Scope and pending continuation targets, straight-line insertion and split branch edges each have legal and malformed bytecode counterparts. An isolated mutation assigning the preceding resume plan to the post-call Release is refused at that exact instruction by unchanged independent validation. Preserve existing structural, initialization and borrow refusal positions.
- VM and native-enabled execution agree on normal and abnormal cleanup traces, including native return/handback before the inserted Release. Existing backend differential, accepted corpus, portable-v1 and seven-workload memory-counter gates pass under ADR-0145's existing requirements.

## Rationale

The next original instruction already names the state entered after successful delivery. Using its plan for the intervening Release does not introduce a second table or change what the resume plan means. Exact independent state distinguishes dispatch, each failed-delivery prefix and completed return; insertion must preserve that distinction.

## Revisit if

An inserted instruction itself transfers a linear owner or a branch edge changes ownership before reaching its target. Such a case needs a separate explicit disposition transition and concrete source or bytecode evidence.
