# ADR-0248: A refused call keeps its arguments in the caller's cleanup

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0080](0080-uses-projects-nominal-captures.md) (implicit cleanup at call entry)
- Reaffirms: [ADR-0082](0082-linearity-is-structural.md) (each owner ends once)

## Problem

A function whose whole body is `hand(a)` can print even when `hand` just returns its
argument. With the guest call depth capped at two, `main` enters the forwarding function
and the next call fails. The caller closes `a`. Both compilers inferred an empty row
for that function when the argument was the last one evaluated.

## Program

[The call-depth law](../../crates/wizc/tests/programs/laws/a_refused_call_closes_the_argument_it_was_given.wzi)
runs out of frames as it passes a ledger down a chain of calls. Its close prints once.

## Decision

At an ordinary function, requirement or function-value call, the caller includes in its
summary the cleanup of the values it owns just before entry. This includes the last
by-value argument and a by-value receiver even when there are no other arguments.
Only successful entry transfers those owners. A loan confers no ownership.

## Rejected

- Charging the callee would give an identity function effects for code it never runs.
- Exempting the last argument would make a function's authority depend on argument order
  even though a refusal closes all of them.

## Interactions

Both compilers use the ownership state before transfer. Effects and tooling report the
possible close in the caller. Authority checks therefore cover that exit. No changes to
memory layout, task scheduling, native calling conventions or component boundaries.

## Migration status

Before the Foundation Baseline, code that forwards a resource may need to name its
close's effects. A pinned project sees the missing effect when it adopts this compiler.

## Acceptance

[The sender check](../../crates/wizc/tests/programs/capabilities/a_close_in_another_task_is_paid_for_by_the_sender.wzi)
requires a diagnostic on the forwarder and accepts the identity function. The call-depth
law checks the observable cleanup.

## Rationale

A frame can run its cleanup while it still owns the argument. Its effect ceiling has to
cover that path for the same reason it covers a panic before an ordinary return.

## Revisit if

A calling convention can guarantee entry before any argument changes hands, including
when the task reaches its memory or call-depth limit.
