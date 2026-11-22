# ADR-0219: A request meter is charged in thread-local batches

- Status: accepted
- Date: 2026-11-21
- Amends: [ADR-0177](0177-three-kinds-of-compiler-limit.md) (when a request sees a stop raised on
  another thread, and how a phase's bill reaches the ledger)

## Problem

Every request limit of [ADR-0177](0177-three-kinds-of-compiler-limit.md) is counted by charges made
where the work happens: one `work` unit per character the lexer reads, per parser event, per lowered
token, per type node and per lookup, and `storage` per logical node and slot. Each charge took the
request's ledger out of its mutex, locked the operation state to add the charge and test the limits,
and locked the ledger again to put it back: three uncontended lock pairs per unit of work. A sampled
profile of the 100K-line scale harness put about 70% of compiler CPU inside that accounting (76% of a
cold open, 77% of a rename), with `Mutex::lock` and `Mutex::unlock` alone at 38% of self time. At one
million lines the cold open took 164 s and a rename was refused on its `work` limit after 24.5 s.
The meters exist to protect the host, and they cost the host most of its time.

## Program

[`generated/selfhost`](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost), the self-hosting rehearsal, and the generated
`regular` project of [benchmarks/scale](../../benchmarks/scale/README.md). Both are checked under
`CompilerLimits::V1`, and nearly every unit their check charges took the locks above.

## Decision

**A thread charges a request's `work` and `storage` from an allowance it draws from the request's
meter, and the meter sees the exact total whenever anything reads or tests it.** An allowance is at
most 1,024 `work` units and 65,536 `storage` bytes (1,024 logical nodes), fixed constants of the
compiler, and never more than the limit leaves after what is settled and what is already lent. A
charge inside the allowance is a thread-local subtraction with no lock and no atomic operation. A
charge past it returns the allowance's remainder, makes the exact charge against the meter under its
lock, and draws the next allowance. The remainder is also returned when the request stops,
publishes, reports its usage or ends an operation, when another request charges on that thread, and
when the thread ends. A phase's own bill accumulates in its phase meter and is written to the
request's ledger once, when the phase finishes or ends. It follows:

1. **Refusal stays at the unit.** Because an allowance never reaches past a limit, a request charged
   from one thread, which every request is, is refused by the same charge, naming the same field,
   as when every unit was charged under the lock. The bound the owner set for this change, that a
   refusal may land at a batch boundary but no request completes past its limit by more than one
   batch, holds in the stronger form: no request completes past its limit at all. If two threads
   ever charged one request, the second would hold at most one batch, which bounds how far the
   first can be refused early.
2. **Consumed amounts are exact.** The usage a request reports, the usage a refusal stops at and the
   usage a published request has are the sum of every charge made, because each of those reads
   returns the reading thread's allowance first. The stored bill of a phase, which a cache hit
   replays, is the same sum it was.
3. **A stop raised on another thread is seen within one batch.** A cancellation, or the
   invalidation an overlapping claim makes from another thread, is seen by the working thread at its
   next poll or when its allowance runs out, whichever comes first: at most 1,024 `work` units or
   65,536 `storage` bytes after the stop. Polls stay where they were, at operation, phase, query,
   lease and publication boundaries. A stop raised on the working thread returns its allowance, so
   the next charge there returns the stop, as before.

For one input, one profile and one compiler, a request is refused or completes identically on every
run and every machine.

## Rejected

- **Refuse at the batch boundary.** Letting an allowance run a whole batch past the remaining room
  would be as fast and still deterministic, but a refusal would land up to a batch late and the
  usage at a refusal would include work the limit did not admit. Capping the allowance by the room
  costs one comparison per batch and keeps ADR-0177's exact refusal.
- **An atomic counter per request.** A shared `fetch_add` per charge removes the lock but keeps an
  atomic read-modify-write per character and per node, and an exact limit test then needs a
  compare-and-swap loop. The charges are made by one thread at a time, so a shared counter pays for
  concurrency the charges do not have.
- **Coarser charges, such as one per token instead of one per character.** That changes the units,
  so every bill, every retained work figure and the meaning of a declared `work` limit move with it.
  With the charge itself cheap, the units can stay what ADR-0177 and the accounting version name.
- **Check the stop flag on every charge.** It makes a cancellation from another thread visible at
  the next unit, at the price of a shared load per unit. Cancellation is a request to stop soon, not
  at a unit; rustc and Salsa test it at query boundaries, and one batch is microseconds of work.

## Interactions

- **Concurrency:** the allowance is per thread. The meter's lock is taken once per batch and covers
  only the meter's state; no lock is held across lexing, parsing, checking or a callback.
- **Tooling:** an LSP `$/cancelRequest` stops the running request within one batch of its charges.
  The scale harness's `cancellation` record measures the time from the signal to the answer. The
  `compiler-memory` job's cases and thresholds are unchanged: its budget refusal is refused at the
  same unit, and its output is the same on every run.
- **Self-hosting:** the batch sizes are compiler constants, outside the specification, like the
  metered values of ADR-0177.
- **Memory, effects, authority, native and component boundaries:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning changes,
no bill changes and the accounting version stays 1. What moves is timing, and the moment a stop
raised on another thread is observed.

## Acceptance

`declared_limits_refuse_exactly_and_deterministically_on_generated_programs` in
`crates/wizc/tests/differential.rs` pins a cold request refused one unit short of its need and
answered at its need, the need equal across runs, and a cancellation from another thread ending in
the answer or the typed cancellation. The scale harness records each edit's work and storage usage,
which equals the usage recorded before this change for the same generated project.

## Rationale

The design is the per-CPU counter of the Linux kernel's `percpu_counter`: each CPU adds to a local
delta and folds it into the shared count under the counter's lock only once the delta reaches a
batch, and `__percpu_counter_compare` sums exactly when the count is within a batch of the value it
is compared with. Here the thread is the CPU, a settle is the fold, and capping the allowance by the
remaining room is the exact comparison near the limit. The allowance itself is the quota slice of
the scheduler's CFS bandwidth control, where each CPU draws a slice of runtime from the group's
global pool (`sched_cfs_bandwidth_slice_us`) and returns what it does not use, as a per-thread cache
in an allocator draws objects from a central list in batches. Cancellation follows rustc's and Salsa's
practice of checking at query boundaries rather than per token. Together they keep every guarantee
the meters give and remove the locks from the units.

## Revisit if

A request's work is split across threads, which makes the early refusal in decision 1 reachable and
calls for the exact sum across threads that `percpu_counter_sum` makes; or a caller needs a
cancellation observed sooner than one batch.
