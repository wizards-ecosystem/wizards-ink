# Editor retention results

Every number here is one sample on one machine. The method is in
[README.md](README.md); the rule it is judged against is the plateau, not a ceiling. Earlier
runs and the raw records are at the [evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/RESULTS.md).

## Soak at 80cf76c

Measured on 2026-10-29 on the laptop reference machine, The-Wizards-Wand (LMDE 6, Intel
Core i7-10510U, 31 GB), `x86_64-unknown-linux-gnu`, Rust 1.97.1, release profile, from the clean
tree of `80cf76c5a08f1883b03ecf58830ef476187fe1a0`, with the gate described in
[README.md](README.md). The command was
`WIZZY_RETENTION_SOAK=1 cargo test --release --locked -p wizc --test retention -- --nocapture`.
It ran on the idle laptop directly after the candidate's scale gate and first memory sample, under
[ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
with the Actions runner stopped and no other job on the laptop; it measures live bytes and
owner counts, not time, so it took no settle interval of its own. The output was written outside the tree, from a
worktree that was clean before and after. Total run 5,882.6 s; 14 tests
passed.

The retained record, at the evidence tag, is `benchmarks/editor-retention/soak-2026-10-29.json` (SHA-256
`71518190ad84791406080806cfb945f8a90ee1473fb8e69c37f8d20ec9203acb`). It holds every
workload's samples over the 26 semantic and 38 ordinary owner dimensions the gate holds to
the plateau; this section names the machine and commit.

| Workload | Operations | Wall | Floor, first half | Floor, second half | Growth | Allowed | Detectable per operation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `alternating-edits` | 100,000 | 45.4 s | 2,882,491 | 2,882,491 | 0 | 110,574 | 2.5 B |
| `prepared-and-discarded` | 100,000 | 547.9 s | 2,892,939 | 2,892,939 | 0 | 110,738 | 2.5 B |
| `budget-failures` | 25,000 | 64.5 s | 2,903,819 | 2,903,819 | 0 | 110,908 | 10.1 B |
| `cancelled-edits` | 25,000 | 118.2 s | 2,916,355 | 2,916,355 | 0 | 111,104 | 10.2 B |
| `file-cycling` | 50,000 | 621.0 s | 7,870,552 | 7,870,552 | 0 | 188,513 | 8.6 B |
| `buffer-open-close` | 25,000 | 1897.8 s | 2,525,087 | 2,525,087 | 0 | 104,990 | 9.6 B |
| `session-cycles` | 50,000 | 2587.2 s | 2,535,793 | 2,535,793 | 0 | 105,157 | 4.8 B |

Bytes are live allocated bytes from the benchmark's counting allocator, as in the earlier
tables. Every byte floor is flat, the second half's floor equal to the first half's in all
seven workloads, and every owner floor passed the rule that allows it no growth.

This is one run on one machine, so it does not measure variance. It supports the
retained-state plateau [G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
requires, within the sensitivity in the last column. It is a hand-run quiet-host record, not a
nightly job, and live allocated bytes is not resident set size. The same test at ordinary
counts runs in the merge tier.

## What the numbers do not say

- One machine, one toolchain pairing, one run per record. No variance is measured.
- The byte rule cannot see sustained growth below its allowance divided by the
  second-half operations: about 2 bytes per operation for the 100,000-operation
  workloads, between 3.5 and 7 for the 50,000-operation ones depending on their floors,
  and about 8 for the 25,000-operation ones. The 2026-09-07 and 2026-10-03 tables state
  the limit per workload. A flat floor over a finite window is evidence within that
  sensitivity, not a proof that nothing grows.
- The owner rule, gated since 2026-10-03, has no allowance, so one record more on a
  floor fails it, but it compares floors and cannot see a leak that stopped growing
  before the first sample. The structural bounds are what catch that, and they are
  only as tight as the two-version structure they encode.
- Live allocated bytes is not resident set size. The allocator's own retained arenas and
  fragmentation are outside this count by construction.
- In the runs of 2026-09-06 and 2026-09-07, `file-cycling` held a spare source input for
  each of the 100 files it edited: bounded by the project, but not zero. Since the inputs
  became arena records, its session holds the active version of every input and the
  spare's one other, 103 sources and modules for its 102 inputs.
- The one-token edit still re-checks the whole program ([G-028](../../ROADMAP.md)), so
  these wall times are dominated by checking, not by retention.
