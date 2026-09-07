# Editor retention results

Every number here is one sample on one machine. The method is in
[README.md](README.md); the rule it is judged against is the plateau, not a ceiling.

## soak-2026-09-06.json

Measured across 2026-09-06 into 2026-09-07 on Windows 11, one machine,
`x86_64-pc-windows-gnu`, Rust 1.97.1,
release profile, from the working tree described in
[the hardening record](../../docs/research/hardening-pass-2026-09-06.md). Total run
1,876 s. The retained record is [soak-2026-09-06.json](soak-2026-09-06.json).

| Workload | Operations | Wall | Floor, first half | Floor, second half | Growth | Allowed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `alternating-edits` | 100,000 | 11.4 s | 1,426,122 | 1,427,914 | 1,792 | 87,819 |
| `prepared-and-discarded` | 100,000 | 427.9 s | 1,429,365 | 1,431,157 | 1,792 | 87,869 |
| `budget-failures` | 25,000 | 61.2 s | 1,163,943 | 1,165,735 | 1,792 | 83,722 |
| `cancelled-edits` | 25,000 | 90.1 s | 1,139,275 | 1,140,843 | 1,568 | 83,337 |
| `file-cycling` | 50,000 | 481.1 s | 5,802,498 | 5,804,290 | 1,792 | 156,200 |
| `session-cycles` | 50,000 | 804.1 s | 777,537 | 779,329 | 1,792 | 77,685 |

Bytes are live allocated bytes from the benchmark's counting allocator.

**The floors are flat.** Every workload moves its floor by between 1,568 and 1,792
bytes across the whole run, and the figure does not vary with the operation count: it is
the same for the 25,000-operation workloads as for the 100,000-operation ones. That size
is the measurement's own sample vector growing (33 samples of a `Sample`), not the
session's. Nothing in the run is proportional to how many edits went by.

The owner counts are constant throughout: 10 source inputs and one spare for the small
project, 102 and 100 for the wide one, one program input and at most one spare, five
trait tables.

> **Correction, 2026-09-07:** this run was taken with the harness as it was on
> 2026-09-06. Two of its statements are narrower than they read. The `cancelled-edits`
> workload counted every error as a withdrawal, so its refusal count does not identify
> which failure occurred; the harness now classifies each outcome exactly and the next
> retained run carries the classes. And the byte rule's allowance is its sensitivity:
> this run establishes that no workload's floor rose by more than its allowance over the
> window, which is about 2 bytes per operation for the 100,000-operation workloads and
> about 8 for the 25,000-operation ones, not that there was no growth at all
> ([README.md](README.md#the-rule)). The numbers above are unchanged.

## What the numbers do not say

- One machine, one toolchain pairing, one run. No variance is measured.
- The byte rule cannot see sustained growth below its allowance divided by the
  second-half operations: about 2 bytes per operation for the 100,000-operation
  workloads, about 4 for the 50,000-operation ones and about 8 for the 25,000-operation
  ones in this run.
- Live allocated bytes is not resident set size. The allocator's own retained arenas and
  fragmentation are outside this count by construction.
- `file-cycling` holds a spare source input for each of the 100 files it edits. That is
  bounded by the project, which is the point, but it is not zero: a project keeps two
  input slots per file it has been edited in.
- The one-token edit still re-checks the whole program ([G-028](../../ROADMAP.md)), so
  these wall times are dominated by checking, not by retention.
