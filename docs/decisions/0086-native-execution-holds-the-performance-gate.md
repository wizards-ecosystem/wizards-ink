# ADR-0086: Native Execution Holds the Performance Gate

- Status: accepted
- Extended by: [ADR-0145](0145-wir-m-states-every-move.md) (defines the ownership-explicit WIR-M the native tier consumes)
- Superseded in part by: [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (the 1.5× threshold and the churn harness as the performance gate)
- Amended by: [ADR-0180](0180-two-engines-with-separate-jobs.md) (native execution reaches a program ahead of time through `wzi build`, not as a tier inside `wzi run`)
- Amended by: [ADR-0216](0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md) (the memory counter agreement is two laws, balance and agreement of the logical counters, checked for every run program)
- Date: 2026-08-28
- Amends: [ADR-0010](0010-memory-optimized-rc.md)

## Problem

ADR-0010 selects compiler-optimized reference counting and says that a wide miss on the
memory benchmark gate after reuse and elision requires a per-thread tracing-heap prototype.
The implementation now supplies the evidence that clause was intended to obtain, but it
also separates allocator cost from execution cost more sharply than the original revisit
condition anticipated.

On the committed Windows comparison, every row misses the 1.5× Go threshold. The published
three-sample baseline ranges from 26.215× to 789.685× Go. Since then, direct scalar slots,
borrowed projections, typed loop control, scalar release elision, reusable aggregate
payloads, and an active-frame reuse pool have reduced representative diagnostic runs
substantially without changing the conclusion:

- unique COW performs no allocation or clone in its hot loop and still takes about 147 ms
  against a published Go median of 0.3865 ms, roughly 379×;
- frame reuse performs 1,000,002 logical allocations with 999,999 pool reuses and only
  three system allocations, yet remains about 219–223 ms against 10.8009 ms, roughly
  20.5×;
- immediate scalar children no longer enter the deferred heap-drop queue, removing the
  shared-COW queue spike without making bytecode competitive with native Go.

A tracing heap cannot improve an allocation-free hot loop. Prototyping one would therefore
answer a question the measurements have already excluded while changing the memory model
that successfully supplies uniqueness, deterministic destruction, and reuse.

The existing backend sequence places Cranelift after Wasm and packaging. That would make
the package boundary depend on a performance gate that the only production execution tier
cannot plausibly hold.

## Decision

**Compiler-optimized reference counting remains the memory model, and a Cranelift native
execution tier moves before the package boundary.** The v0.2 churn threshold compares
native Wizzy execution with native Go. The bytecode VM remains the portable scheduler,
semantic implementation, and differential oracle; it is not required to match native-code
throughput.

The native tier consumes the same ownership-explicit WIR-M as the VM. RC insertion and
elision, borrowing, cleanup, and reuse remain backend-independent compiler decisions.
Lowering may be incremental: a body or region whose operations are not yet native may
exit to the VM through a documented generic boundary. Such exits are an implementation
stage, not a second language meaning, and the package gate requires the whole committed
benchmark corpus to run through general native lowering with matching checksums. No
source-name, benchmark-shape, checksum, or workload-specific recognition is permitted.

Native and VM execution must agree on output, panic text and frames, driver observations,
resource cleanup, cancellation, and memory counters for every operation each native
lowering implements. The ordinary corpus differential remains the semantic gate; the
committed churn harness is the performance gate. Packaging and the outer library ring do
not begin until both hold.

## Rationale

The allocation-free row is a controlled negative result for allocator alternatives. The
same-frame row independently shows that the selected allocator mechanism is active and
effective. Both locate the remaining gap in bytecode dispatch and uniform runtime
representation, which native lowering removes while preserving WIR-M ownership law.

Moving the already-decided Cranelift backend earlier changes sequencing, not language
semantics or the trusted memory mechanism. It also keeps one optimizer per job: WIR-M owns
semantic and ownership transforms; Cranelift owns machine instruction selection, register
allocation, and local optimization.

## Revisit if

General native lowering of the committed corpus still misses the 1.5× Go threshold after
profiles show machine-code dispatch and representation overhead are no longer dominant.
Any replacement ADR must carry the per-row profiles and counters and must explain the
allocation-free unique-COW result. A different collector is considered only if allocation
or reclamation is then measured as the dominant cost.
