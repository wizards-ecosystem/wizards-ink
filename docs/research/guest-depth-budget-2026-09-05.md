# Guest call-depth budget: accepted contract, 2026-09-05

The owner accepted the complete G-027 proposal on 2026-09-05 with the answer **Accept the
proposed contract**. [ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)
records the normative decision. The [compact evidence packet](artifacts/guest-depth-contract-2026-09-05/README.md)
preserves the original proposed wording, scoped static input map, legacy predicates,
fourteen-case plan and separately recorded acceptance with exact hashes.

This work specifies one immutable per-task guest-call budget, default 65,536 and supported
configuration range 0 through 65,536, plus a typed FD-08 outcome and native continuation
obligations. It changes no runtime source. Current fixed-4,000 behavior and native guards
remain implementation limitations until G-027 lands. The proposed future test controls
have not run, and the existing arithmetic/Core/backend gates do not cover them.

## Acceptance plan

All fourteen named cases below remain pending. Their complete input shapes, expected
observations and backend applicability are retained unchanged in
`proposal/acceptance.json.gz` in the packet; this list does not narrow them.

| Case | Distinguishing control |
| --- | --- |
| `entry_zero_and_one` | Limit 0 refuses root before its body; limit 1 admits it |
| `four_frame_named_chain` | Limits 3 and 4 distinguish admission and exact attempted depth |
| `closures_and_function_values` | Closures and named callable values obey the same 2/3 boundary |
| `loops_and_sequential_calls` | Loops add no depth; retired sequential calls release permits |
| `constant_defaults_are_synthetic` | Lawful literal/constructor/arithmetic defaults and constants add no guest frame |
| `refused_transferred_resource_and_inout` | Refusal closes transferred ownership once, newest first, with no body or copy-out |
| `cleanup_entry_at_saturation` | Implicit close enters at the limit; ordinary helpers still face the same limit |
| `cleanup_with_one_remaining_guest_slot` | Implicit close excludes its own entry; a helper can use the remaining slot, unlike explicit close |
| `task_roots_and_parent_ancestry` | Children inherit configuration, have fresh counters and reserve roots before publication |
| `first_child_limit_and_shielded_cleanup` | First typed child cause cancels siblings; shielded cleanup and suppression finish |
| `native_handoff_and_summaries` | Native summaries, standalone calls, transfer, cancellation and fuel preserve admission and continuation |
| `repl_and_fresh_execution` | Entry permits retire without discarding saved locals or resuming failed frames |
| `primary_cause_precedence` | Panic, cancellation, resource limit and termination retain existing primary/suppressed order |
| `profile_and_abstract_minimum` | Default/configuration boundaries and abstract accounting through 65,536; no deep-execution claim |

### Zero-limit cleanup/spawn refinement

Independent law review identified a reachable boundary within the existing
`entry_zero_and_one` and `task_roots_and_parent_ancestry` controls. Retain every original
input and expectation in the fourteen-case plan. Add the following finite control to
those same cases; it is pending and does not create a fifteenth case or alter the
immutable original proposal/acceptance artifact.

Use limit zero for a standalone host entry that has already taken two ordinary resource
arguments. The newest argument's implicit close consumes its own resource, then attempts
one spawn inside a nested scope. The other resource has an ordinary close so remaining
cleanup can be observed independently. No entry body or child thunk should run.

- Preserve the original host-entry resource-limit as primary, with limit 0 and attempted 1.
- Exempt close enters at zero; child-root admission produces a typed suppressed
  resource-limit with limit 0, attempted 1, prepared-child identity, spawn site and thunk.
- The refused child is never in the scope's registered children or runnable queue. Its
  pending capture/entry owner retires through refused-call cleanup with no permit release.
- Depth remains zero: neither refusal acquires a counted permit, and implicit close
  neither increments nor decrements it. Both transferred resources close exactly once in
  reverse ownership order, and the enclosing scopes reach quiescence.

Apply the cleanup/spawn refinement to VM, native/VM-boundary and simulation paths that
support resources and tasks. Keep the original scalar entry 0/1 controls on tree, native
and detached-image paths unchanged; this adds no unsupported resource/task surface there.
Expectations come from the separate transition oracle, not production admission logic.

The plan uses small limits for ordinary programs. Abstract owner accounting at 65,536 is
not a host-memory or native-stack measurement. Native permits must preserve real compiled
execution, including guarded-return summaries; task ancestry and the near-limit implicit
close helper are intentional behavior changes. No aggregate task quota, automatic replay,
catch construct, or successful arbitrary-cleanup guarantee is added.

The isolated documentation checkout is based on `ea4c11bbb8ff309f60d86b6d34ee1cb0f25fbd6b`.
The original proposal's input state is separately identified in its retained map. Neither
source identity is a claim that this documentation revision or future runtime passed an
execution gate. Subsequent implementation must retain its own source identities and
independent ordinary-program observations before G-027 can be called held.

## Coordinated law integration

The [retained law review](artifacts/guest-depth-law-review-2026-09-05/README.md)
preserves the original coordinated patch, its documentation checks, the independent
review and all five correction pairs. Root integrated them on
`dfeb4613b1bfa486b9a3baacd181b81807eb5665`, preserving the newer ownership-oracle
fixture and editor/worktree index entries. The zero-limit refinement above and the
matrix-table correction are part of this integration; the original proposal and
review records remain unchanged.

The [combined integration record](artifacts/guest-depth-law-integration-dfeb461/README.md)
binds that composition and its repository checks. Runtime source retains the same
1,555-file compiler identity as the preceding editor/Salsa checkpoint. Passing existing
tests after the law amendment does not implement or validate the fourteen pending
execution-budget controls.
