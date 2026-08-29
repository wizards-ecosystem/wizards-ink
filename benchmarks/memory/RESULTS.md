# Historical memory gate summary — 2026-08-29

This file preserves the medians and counters reported for a five-sample native comparison.
It is not a reproducible gate record: the raw per-sample JSON, executable hashes, and exact
prebuilt Go reference were not committed. The repository therefore cannot independently
verify this historical run, and this summary alone does not establish that the current
revision holds the gate. New gate runs use the schema-2 output described in
[README.md](README.md), retain every sample and source/tool hash, and write that record with
`-Out`.

The contemporaneous note records Windows 10.0.26200 x64, a 13th Gen Intel Core i7-13700KF,
Rust 1.97.1, Go 1.26.4, one Go logical processor, and five samples. It says the Go
executable was a locally prebuilt copy of `reference.go`, but neither its hash nor its raw
output survives, and the original script had no prebuilt-runner mode. That provenance
cannot now be recovered from a timestamp. The reported procedure warmed both runners,
timed only execution, ran for at least 250 ms when one iteration was shorter, checked equal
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
and motivated moving general Cranelift lowering before packaging in ADR-0086. A fresh
schema-2 run must be retained before the native result is treated as auditable evidence
that the pre-package performance gate is held.
