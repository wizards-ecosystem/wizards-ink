# Memory gate result — 2026-08-29

The five-sample native comparison holds the v0.2 performance gate. Every workload
produced the same checksum as its Go reference, every median stayed within 1.5× Go, and
the runner's control-flow/call-graph verifier confirmed that every reachable loop and
recursive hot path had complete native lowering before measurement began.

Environment: Windows 10.0.26200 x64, 13th Gen Intel Core i7-13700KF, Rust 1.97.1,
Go 1.26.4, one Go logical processor, five samples. The Go executable was the locally
prebuilt copy produced from this benchmark's `reference.go`; its timestamp follows that
source by four minutes. The Go compiler was no longer present on `PATH` for this final
validation, so the already-built reference was reused rather than silently replaced.
Both runners warmed each workload, timed only execution, ran for at least 250 ms when one
iteration was shorter, and produced the same checksum. Values below are medians.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 4.653 ms | 3.650 ms | 1.275× | pass |
| unique COW mutation | 0.486 ms | 0.385 ms | 1.264× | pass |
| shared COW mutation | 1.469 ms | 3.965 ms | 0.371× | pass |
| 100k green-thread fan-out | 83.626 ms | 57.658 ms | 1.450× | pass |
| one-million-node deep drop | 5.478 ms | 19.014 ms | 0.288× | pass |
| same-frame reuse | 9.354 ms | 9.871 ms | 0.948× | pass |
| list/map churn | 2.806 ms | 1.955 ms | 1.436× | pass |

The untimed counter pass establishes that the speed result still exercises the intended
memory mechanisms:

- recursive churn balanced all 614,002 allocations and frees and ended with zero live;
- unique COW performed three total heap allocations and zero COW clones after setup;
- shared COW recorded exactly 5,000 COW clones, 4 system allocations, and 4,999 reuses;
- same-frame reuse recorded 1,000,002 logical allocations, 999,999 reuses, only 3 system
  allocations, no retains, and balanced frees;
- deep drop reclaimed every one of 2,000,005 allocations, drained 1,998,976 values
  iteratively across 25 scheduler turns, and never exceeded the 256-value turn budget;
- green fan-out balanced all 200,003 logical allocations and drained all 98,976 deferred
  values;
- every workload ended with zero live and zero pooled reclaimable cells.

The original 2026-08-28 three-sample VM baseline missed the gate by 26×–790×. It remains
the evidence that moved general Cranelift lowering before packaging in ADR-0086; this
result is the evidence that the resulting pre-package performance gate is now held.
