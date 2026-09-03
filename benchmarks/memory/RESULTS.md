# Memory gate results

## Source-bound run, 2026-09-02 (schema 3)

**All seven rows hold.** Five samples, retained record in
[gate-2026-09-02.json](gate-2026-09-02.json), measured at
`2026-09-03T01:26:23.5310200Z` from clean commit
`12e15648c58d6d3703af6284ad2bf881f1168804` and tree
`5c13af7f16f7053904e356360a80c3fe1ef2fb1e`. Its SHA-256 is
`e3de26dfcbe86dfc8391664f17219ff4a2027ae974b49b2554dfeba1fb17d28f`.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 2.051331 ms | 2.559205 ms | 0.802× | pass |
| unique COW mutation | 0.477989 ms | 0.379406 ms | 1.260× | pass |
| shared COW mutation | 1.473677 ms | 4.062579 ms | 0.363× | pass |
| 100k green-thread fan-out | 49.460866 ms | 55.287400 ms | 0.895× | pass |
| one-million-node deep drop | 3.712182 ms | 16.409231 ms | 0.226× | pass |
| same-frame reuse | 9.262596 ms | 7.211320 ms | 1.284× | pass |
| list/map churn | 2.555359 ms | 1.992913 ms | 1.282× | pass |

Windows 10.0.26200 x64, 13th Gen Intel Core i7-13700KF,
`rustc 1.97.1 (8bab26f4f 2026-07-14)`,
`cargo 1.97.1 (c980f4866 2026-06-30)`, and
`go version go1.27.0 windows/amd64`, with five samples. This is the first record taken
after task retirement stopped draining its remaining deferred-drop queue in one step. It
is the same machine and toolchain as the 2026-09-01 run below, so the rows are
comparable: nothing regressed, and same-frame reuse moved from 1.492× to 1.284×, off the
edge of the gate it was 0.008× inside. It remains source-bound evidence on one machine,
not a general speed or variance claim.

**These seven workloads cannot see that repair, and their counters say so.** Every
deferred-drop counter in this record is byte-identical to the 2026-09-01 one:
`peak_deferred`, `deferred_enqueued`, `deferred_drained`, `deferred_turns`, and
`max_deferred_batch` all match, row for row. That is not a null result about the repair;
it is a fact about the gate. None of these workloads retires a green thread that is still
holding deferred work while other threads run, which is the only shape the repair changes.
`green_fanout` defers all 98,976 of its values in `main` after the joins, and `deep_drop`
is sequential, so in both the queue simply outlives the program either way.

The new `unbudgeted_drained` field counts values retired outside a scheduler turn. Only
teardown reaches it, and the counters show what that costs: `green_fanout` retires all
98,976 there, and `deep_drop` retires 1,992,576 of its 1,998,976 after 25 budgeted turns.
A program whose large drop is its last act has no remaining turns to spread the work over.
The per-turn bound is a latency law about threads that are still running; at teardown none
is. The evidence that the retirement path is bounded is
`a_retiring_task_hands_its_drops_to_the_scheduler` in `crates/wizc/tests/memory.rs`, not
this gate, and adding a workload of that shape here would be the honest way to close the
distance.

## Source-bound run, 2026-09-01 (schema 3)

**All seven rows hold.** Five samples, retained record in
[gate-2026-09-01.json](gate-2026-09-01.json), measured at
`2026-09-01T15:42:39.1502204Z` from clean commit
`b7b248ae86e93b9fd33917fdcb9c88740abd4fc3` and tree
`61d4ba70907b3438535d76919a2d90b8ec0099fd`. The record carries every raw sample,
source identity and cleanliness, toolchain versions, executable hashes, and hashes of the
runner and workload sources. Its SHA-256 is
`5610e66aff43c53f3eae949de54f2a715991c3bca893f87f6d93c71a5e61b088`.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 2.073365 ms | 2.647718 ms | 0.783× | pass |
| unique COW mutation | 0.477832 ms | 0.382942 ms | 1.248× | pass |
| shared COW mutation | 1.474214 ms | 4.089074 ms | 0.361× | pass |
| 100k green-thread fan-out | 49.098833 ms | 57.484320 ms | 0.854× | pass |
| one-million-node deep drop | 3.715179 ms | 16.437181 ms | 0.226× | pass |
| same-frame reuse | 10.505383 ms | 7.042472 ms | 1.492× | pass |
| list/map churn | 2.520614 ms | 1.940379 ms | 1.299× | pass |

Windows 10.0.26200 x64, 13th Gen Intel Core i7-13700KF,
`rustc 1.97.1 (8bab26f4f 2026-07-14)`,
`cargo 1.97.1 (c980f4866 2026-06-30)`, and
`go version go1.27.0 windows/amd64`, with five samples. Checksums and exact counters
matched, every workload ended with zero live objects, and the runner verified the
mechanically native hot-path boundary. Same-frame
reuse is only 0.008× inside the threshold, so this is source-bound evidence on one machine,
not a general speed or variance claim.

The later Batch 6 working-tree changes affect compiler candidate-selection and query code,
tests, and public wording only; they do not change the memory engine, native hot paths,
benchmark sources, or runner bound by this record. At the time of this run task
finalization still drained its remaining deferred-drop queue without the accepted
per-turn bound, and this record did not close that gap: zero-live counters and a
performance pass do not establish a latency law. The 2026-09-02 run above is the first
taken after that path was repaired.

## Source-bound run, 2026-08-31 (schema 3)

**All seven rows hold.** Five samples, retained record in
[gate-2026-08-31.json](gate-2026-08-31.json), produced from a detached clean checkout of
commit `d2291cd0e547dd96e5ed913fa900d9ab72f9e62b` and tree
`9fd31ada15125ed64e5c914de140d8274f4c77f5`. The record carries every raw sample, exact
source revision and cleanliness, toolchain versions, executable hashes, and hashes of
`reference.go`, `run.ps1`, and every workload. Its SHA-256 is
`e974b924d40ccc339ef6a6e2a16a3ab8261f1086c4d38db8cd981ddb55e9c19f`.

| Workload | Wizzy native | Go | Ratio | 1.5× gate |
| --- | ---: | ---: | ---: | --- |
| recursive allocation churn | 2.099 ms | 2.483 ms | 0.845× | pass |
| unique COW mutation | 0.481 ms | 0.381 ms | 1.262× | pass |
| shared COW mutation | 1.491 ms | 4.055 ms | 0.368× | pass |
| 100k green-thread fan-out | 48.964 ms | 55.755 ms | 0.878× | pass |
| one-million-node deep drop | 3.543 ms | 17.254 ms | 0.205× | pass |
| same-frame reuse | 9.528 ms | 7.077 ms | 1.346× | pass |
| list/map churn | 2.428 ms | 1.937 ms | 1.253× | pass |

Windows 10.0.26200 x64, 13th Gen Intel Core i7-13700KF, Rust 1.97.1, Go 1.27.0, five
samples. Checksums matched on every pair, and the runner verified every reachable loop and
recursive hot path before timing. All seven ran on the Cranelift tier without crossing the
generic VM boundary.

The preceding post-fix schema-2 run remains retained in
[gate-2026-08-30.json](gate-2026-08-30.json), SHA-256
`1b65c4efe650029fa3e78f8d7bbeea666c83b3a31bd4db9cea8a73fc21334d5f`. Schema 3 adds the
clean commit and tree identity required to bind the measurements to reachable source.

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

Fan-out is now **48.964 ms at 0.878×**, faster than the historical figure and faster than
Go.

### Recursive allocation churn: the representation arena was scoped incorrectly

The first retained schema-2 record put this row at 4.559 ms against Go's 2.511 ms, or
1.816×. Its guest counters were accurate but did not locate the host-side cost. Native
recursive aggregates already use one flat append-only field arena rather than one host
allocation per node. A fresh VM state nevertheless discarded that arena's capacity, so
each repeated invocation regrew and copied the same multi-megabyte `Vec` from zero.

The compiled native program now retains one cleared high-water field buffer. Each live VM
state still receives distinct storage, and a buffer returns only after the last aggregate
sharing that storage dies. The pool retains at most one buffer, has a non-panicking drop
fallback, and does not alter guest allocation, retain/release, COW, or free counters.
Tests cover simultaneously live VMs, reuse by a later VM, delayed return through shared
handles, largest-buffer selection, and a borrowed-pool destructor.

The authoritative rerun measures 2.099 ms against 2.483 ms, or 0.845×. Its evidence run
still reports exactly 614,002 logical allocations and frees, 613,742 system allocations
and frees, 260 guest reuses, and zero live objects. This distinguishes native
representation-buffer reuse from changing the language heap or its accounting.

## Historical summary, 2026-08-29 (not reproducible)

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
