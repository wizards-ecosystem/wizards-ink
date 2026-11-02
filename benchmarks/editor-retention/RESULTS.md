# Editor retention results

Every number here is one sample on one machine. The method is in
[README.md](README.md); the rule it is judged against is the plateau, not a ceiling.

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

The retained record is `benchmarks/editor-retention/soak-2026-10-29.json` (SHA-256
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

## soak-2026-09-06.json

Measured across 2026-09-06 into 2026-09-07 on Windows 11, one machine,
`x86_64-pc-windows-gnu`, Rust 1.97.1,
release profile, from the working tree described in
[the hardening record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/hardening-pass-2026-09-06.md). Total run
1,876 s. The retained record is [soak-2026-09-06.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/soak-2026-09-06.json).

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

## soak-2026-09-07.json

Measured on 2026-09-07 on the same Windows 11 machine, `x86_64-pc-windows-gnu`, Rust
1.97.1, release profile, with the harness changes described in [README.md](README.md):
sample storage allocated before the first sample, all five owner dimensions gated, and
every withdrawal classified. That harness reached `main` in commit
`8a439d2684e2f17f5432745ebff729e4d16eff27`; the run predates the merge and was taken from
the candidate revision that became it. Other gates were compiling and running on the host
at the same time, so the wall times carry that contention. Total run 1,889 s.
The retained record is [soak-2026-09-07.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/soak-2026-09-07.json).

| Workload | Operations | Wall | Floor, first half | Floor, second half | Growth | Allowed | Detectable per operation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `alternating-edits` | 100,000 | 12.5 s | 1,428,832 | 1,428,832 | 0 | 87,861 | 2.0 |
| `prepared-and-discarded` | 100,000 | 431.1 s | 1,430,395 | 1,430,395 | 0 | 87,885 | 2.0 |
| `budget-failures` | 25,000 | 60.3 s | 1,163,293 | 1,163,293 | 0 | 83,712 | 7.6 |
| `cancelled-edits` | 25,000 | 89.7 s | 1,136,617 | 1,104,544 | -32,073 | 83,295 | 7.6 |
| `file-cycling` | 50,000 | 503.0 s | 5,798,536 | 5,798,536 | 0 | 156,138 | 7.1 |
| `session-cycles` | 50,000 | 791.9 s | 771,895 | 771,895 | 0 | 77,596 | 3.5 |

Bytes are live allocated bytes from the benchmark's counting allocator. The last column
is the allowance divided by the operations in the second half of the window: the smallest
sustained growth per operation the rule could have detected in that workload.

**Five floors did not move at all.** With the sample storage allocated before the first
sample, the 1,568 to 1,792 bytes the 2026-09-06 run attributed to the harness's own
vector are gone, and the first-half and second-half floors are identical to the byte in
every workload but one. `cancelled-edits` has a lower floor in its second half: its
samples follow operations of three kinds, and the second half's minimum fell on a leaner
one, which the plateau rule allows and does not read as a leak.

The owner counts are constant throughout, and all five are gated in this run: 10 source
inputs and one spare for the small project, 102 and 100 for the wide one, one program
input with one spare wherever a candidate has been prepared and none in `session-cycles`,
and five trait tables.

The withdrawals classify exactly. Of 25,000 requests, 7,741 completed before the
withdrawal reached them, 17,251 were withdrawn during the check, and 8 were withdrawn
after the check finished and before publication. No request produced any other outcome.

## soak-2026-10-03.json

Measured on 2026-10-03 on the same Windows 11 machine (24 logical processors),
`x86_64-pc-windows-gnu`, Rust 1.97.1, release profile, from the clean tree of `lane/spine`
commit `82d34b2077ef71f387caa7b672875f2af0bccbb7`, with the gate described in
[README.md](README.md): the owner rule beside the structural bounds and the
`buffer-open-close` workload. The machine was not quiet. Other contributors' builds and
tests held both other build slots in 63 of the 72 one-minute load samples taken while the
workloads ran and one of them in 7 more, and the processor load ranged from 3 to 100
percent, with a median of 50, so the wall times carry that contention. Total run 4,624 s.
The retained record is [soak-2026-10-03.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/editor-retention/soak-2026-10-03.json).

This record covers the twelve owner dimensions implemented at that revision. It predates
semantic archive retention and the later persistent-frontend ceilings. The October 9
observer adds fourteen semantic dimensions; its validity control also found that the
older generated names, such as `step0_0`, fail the current canonical naming check and
suppress stored global phases. The corrected fixture uses canonical names and constructs
and reads records to exercise stored shape owners, as described in
[the current method](README.md#the-rule). Those source changes do not extend this historical
run's qualification or alter its raw values. Applicable retained soak evidence for the
expanded observations remains outstanding.

| Workload | Operations | Wall | Floor, first half | Floor, second half | Growth | Allowed | Detectable per operation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `alternating-edits` | 100,000 | 13.6 s | 1,042,234 | 1,042,234 | 0 | 81,820 | 1.9 |
| `prepared-and-discarded` | 100,000 | 797.6 s | 1,046,042 | 1,046,042 | 0 | 81,880 | 1.9 |
| `budget-failures` | 25,000 | 43.4 s | 1,049,850 | 1,049,850 | 0 | 81,939 | 7.5 |
| `cancelled-edits` | 25,000 | 158.7 s | 1,055,314 | 1,055,314 | 0 | 82,025 | 7.5 |
| `file-cycling` | 50,000 | 848.1 s | 3,654,095 | 3,654,095 | 0 | 122,631 | 5.6 |
| `buffer-open-close` | 25,000 | 1,080.6 s | 723,405 | 723,405 | 0 | 76,839 | 7.0 |
| `session-cycles` | 50,000 | 1,679.9 s | 726,958 | 726,958 | 0 | 76,894 | 3.5 |

Bytes are live allocated bytes from the benchmark's counting allocator, and the last column
is the allowance divided by the operations in the second half of the window, as in the
2026-09-07 table.

**Every floor is flat.** In all seven workloads the smallest live-bytes sample over the
second half of the window equals the smallest over the first, to the byte.

**Every owner count and the logical capacity hold one value.** Each of the twelve owner
dimensions the gate now holds to the plateau keeps a single value across a workload's 34
samples, so none has a positive slope against operation count. Where a candidate has been
prepared, in the first four workloads, the small project's session holds 10 module inputs
and four trait tables, and its arenas 40 texts, 11 sources and 11 modules, two programs and
two roots, 46 cells, 42 buckets and 8 free slots in a logical capacity of 496. In
`file-cycling` the wide project's session holds 102 module inputs, and its arenas 408 texts,
103 sources and modules, 414 cells and 410 buckets in a capacity of 3,984. In
`buffer-open-close` and `session-cycles` it holds what a freshly opened session holds: one
program and one root, 39 texts, 10 sources and modules, 41 cells, 40 buckets and 3 free
slots in a capacity of 484. No workload holds a role.

The withdrawals classify exactly. Of 25,000 requests, 10,780 completed before the
withdrawal reached them, 14,217 were withdrawn during the check, and 3 were withdrawn after
the check finished and before publication.

Every first-half floor is lower than the 2026-09-07 run's, by 6 percent in
`session-cycles` (726,958 against 771,895) to 37 percent in `file-cycling` (3,654,095
against 5,798,536). That run kept its inputs, memos and revisions in Salsa; this one keeps
them in the compiler's own arenas
([the spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md)). The
comparison is between two single runs on one machine.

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

## 2026-10-09 ordinary immutable-body observation

The immutable-body stage adds one scalar retirement bill per owned inference-body
occurrence. The existing compiler-root domain counts that actual slot alongside the
body and frozen result, including nested determinism handles and expired anchors;
caller-held snapshots remain excluded. The ordinary gate now consumes twenty-two
semantic and thirty-four total dimensions in every floor, structural bound and raw
JSON. The new counter must equal both body counters.

The source-bound touched-tier capture is
`build/compiler-spine-reports/stored-body-corrected-commit/tier/manifest.json`, with unmodified
stdout and stderr beside its execution receipt. Its ordinary retention JSON contains
the seven workload records and the new nonzero counter. This is the default finite
gate with `WIZZY_RETENTION_SOAK` absent, not a soak or a measure of total process
residency. The preceding thirty-three-dimension observation remains bound to the
initial-catalog stage and the October 3 record keeps its original scope. Applicable
retained unattended evidence and the owner's weekly declaration remain outstanding.

The initial touched tier remains at `build/compiler-spine-reports/stored-body-commit`.
Its library controls passed, but retention failed because an equality mismatch
named the wrong owner. Its twenty-one-name JSON list also shifted values and omitted
the last semantic field, so that raw output does not qualify thirty-four named
dimensions. The corrected tier selects retention and documentation from immutable
comparison tree `35f94c44301c2035c959cff2fde09401289d1bef`; unchanged compiler and library
inputs retain their first passing command. This comparison does not change the task
base or substitute for the final combined checks.

## 2026-10-09 ordinary phase-bill observation

The four stored global phases add one admitted scalar retirement bill to each linearity,
effect, reach and determinism owner. Their counts equal the corresponding phase result
counts under the unchanged active/spare compiler-root domain, including repeated shared
payload occurrences. Caller-held snapshots remain excluded. The gate consumes all
twenty-six semantic and thirty-eight total dimensions in floors, bounds and complete
named JSON. Independent distinct-field serialization controls supplement the actual
equal-count guarantees, and both missing and excess bill occurrences are rejected.

The complete phase-stage touched-tier record is
`build/compiler-spine-reports/phase-owner-final-commit/tier/manifest.json`, with unmodified
stdout, stderr and execution/source hashes in the enclosing report. Its ordinary
retention output observes seven workloads with `WIZZY_RETENTION_SOAK` absent. The
prior thirty-four-dimension body stage and its failed/corrected captures remain above;
this graph change does not refresh the historical soak or establish total process
residency. Applicable unattended qualification, the weekly declaration and actual quiet
Tier A/B remain outstanding.

The writing capture at `build/compiler-spine-reports/phase-owner-writing-library`
retains an archive-test failure: replacing repeated phase field walks made that fixture's
inspection storage exactly zero, and its previous `storage - 1` assertion underflowed.
The corrected control explicitly pins zero storage, retains exact and one-under work,
and preserves ordinary failure, cancellation and panic checks. Actual producer and
composite workspace tests continue to cover storage refusal. This is a changed owner
bill, not a relaxed threshold or a passing result from that failed command.

The initial touched tier at `phase-owner-commit` also remains retained: its selected
library and incremental binaries passed, while a new synthetic mismatch assertion used
an already inconsistent first sample and expected the changed owner to be identifiable.
The corrected control starts from a consistent warmed sample before changing one field;
the real observer equality and original growth gates are unchanged. The first tier's
ordinary plateau passed, but its successful test output was captured by the harness,
so it contains no raw seven-workload JSON qualification. The replacement retention
command at `phase-owner-corrected-commit` retains uncaptured output with every actual
name and value. Comparison tree
`854aeec9ac0ec542c6ca112a2042641dc5fbc81a` preserves the failed input solely for changed-path
selection; it does not advance the original task base or replace the cumulative scope.

The separate complete consumer-module capture at `phase-owner-consumer-modules`
retains fifty-one passing controls and five failures from scalar inspection expectations.
The reviewed test-only corrections preserve full normal payload charging and the original
source and publication assertions. The complete unifier module at
`phase-owner-unifier-corrected` passes all thirty-seven controls, including exact scalar
work with zero workspace storage and a separate real empty-Tuple workspace covering
storage refusal and every actual admission and poll under failure, cancellation and panic.
These ordinary controls do not qualify quiet editor scaling.
