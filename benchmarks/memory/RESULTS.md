# Memory gate results

## Reproducible run — 2026-08-30 (schema 2)

**Six of seven rows hold; the gate does not.** Five samples, retained record in
[gate-2026-08-30.json](gate-2026-08-30.json), which carries every raw sample, the toolchain
versions, the executable hashes, and the hashes of `reference.go`, `run.ps1`, and each
workload.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 4.559 ms | 2.511 ms | 1.816× | **fail** |
| unique COW mutation | 0.472 ms | 0.380 ms | 1.243× | pass |
| shared COW mutation | 1.467 ms | 4.062 ms | 0.361× | pass |
| 100k green-thread fan-out | 49.286 ms | 55.862 ms | 0.882× | pass |
| one-million-node deep drop | 5.425 ms | 16.398 ms | 0.331× | pass |
| same-frame reuse | 10.110 ms | 7.476 ms | 1.352× | pass |
| list/map churn | 2.802 ms | 1.917 ms | 1.462× | pass |

Windows 10.0.26200 x64, 13th Gen Intel Core i7-13700KF, Rust 1.97.1, **Go 1.27.0**, five
samples, checksums equal on every pair, every workload verified natively lowered before
timing. All seven ran on the Cranelift tier; no row crossed the generic VM boundary.

### Green-thread fan-out: a real regression, found and fixed

The first run of this gate put fan-out at 126.754 ms, 2.286×, against a historical
83.626 ms with Go unchanged. Bisection located it exactly: `cd619af` measures 81.7 ms and
`7f122c9` measures 126.9 ms, so the structural-linearity tranche carried it, and every
commit since has been equally slow.

The cause was `retire`, which ran once per finishing thread and removed that thread from
its scope's ledger with `children.retain(...)`, a full linear scan. This workload puts
100,000 threads in one scope, so each of 100,000 retirements walked a ledger of up to
100,000 entries. A retiring thread now clears its own place, and the holes are compacted
once they outnumber the threads still live, which keeps cancellation order and memory
exactly as they were. Removing the scan entirely as a probe gave 48 ms, and the shipped
fix gives the same, so nothing else on that path was material.

Fan-out is now **49.286 ms at 0.882×**, faster than the historical figure and faster than
Go.

### Recursive allocation churn: the yardstick moved, and one real gap

Wizzy is *faster* here than the historical summary below (4.559 ms against 4.653 ms). Go
went from 3.650 ms to 2.511 ms because the reference now builds with Go 1.27.0 where the
historical run used Go 1.26.4. The row crossed the line because Go improved.

The remaining distance is one measured thing rather than a mystery. The untimed counters
report 614,002 allocations and **613,742 system allocations against 260 reuses**: the tree
nodes outlive the frame that built them, so same-frame reuse cannot claim them and nearly
every node becomes its own allocator call, against a Go nursery that bump-allocates them.
Closing this row means a size-classed free list for heap objects that escape their frame.
That is an engine addition, not a defect, and it is not attempted here.

## Historical summary — 2026-08-29 (not reproducible)

This preserves the medians and counters reported for an earlier five-sample native
comparison. It is not a reproducible gate record: the raw per-sample JSON, executable
hashes, and exact prebuilt Go reference were not committed, so the repository cannot
independently verify it, and it does not establish that any revision held the gate.

The contemporaneous note records Windows 10.0.26200 x64, a 13th Gen Intel Core i7-13700KF,
Rust 1.97.1, Go 1.26.4, one Go logical processor, and five samples. It says the Go
executable was a locally prebuilt copy of `reference.go`, but neither its hash nor its raw
output survives, and the original script had no prebuilt-runner mode. That provenance
cannot now be recovered from a timestamp. The reported procedure warmed both runners, timed
only execution, ran for at least 250 ms when one iteration was shorter, checked equal
outputs, and verified native hot-path coverage. Values below are the transcribed medians.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 4.653 ms | 3.650 ms | 1.275× | pass |
| unique COW mutation | 0.486 ms | 0.385 ms | 1.264× | pass |
| shared COW mutation | 1.469 ms | 3.965 ms | 0.371× | pass |
| 100k green-thread fan-out | 83.626 ms | 57.658 ms | 1.450× | pass |
| one-million-node deep drop | 5.478 ms | 19.014 ms | 0.288× | pass |
| same-frame reuse | 9.354 ms | 9.871 ms | 0.948× | pass |
| list/map churn | 2.806 ms | 1.955 ms | 1.436× | pass |

The transcribed untimed counter summary reports that the run exercised the intended memory
mechanisms:

- recursive churn balanced all 614,002 allocations and frees and ended with zero live;
- unique COW performed three total heap allocations and zero COW clones after setup;
- shared COW recorded exactly 5,000 COW clones, 4 system allocations, and 4,999 reuses;
- same-frame reuse recorded 1,000,002 logical allocations, 999,999 reuses, only 3 system
  allocations, no retains, and balanced frees;
- deep drop reclaimed every one of 2,000,005 allocations and drained 1,998,976 deferred
  values iteratively: its 25 budgeted scheduler turns never exceeded the 256-value turn
  budget, and the unbudgeted end-of-task sweep drained the rest;
- green fan-out balanced all 200,003 logical allocations and drained all 98,976 deferred
  values;
- every workload ended with zero live and zero pooled reclaimable cells.

The original 2026-08-28 three-sample VM baseline was reported to miss the gate by 26×–790×
and motivated moving general Cranelift lowering before packaging in
[ADR-0086](../../docs/decisions/0086-native-execution-holds-the-performance-gate.md).
