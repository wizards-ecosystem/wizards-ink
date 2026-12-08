# Scale measurement results

Every number here is one sample from one machine, read from the retained records
identified with its table. An external record is identified by its path and SHA-256. Raw
records and every earlier run are at the [evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md).
The method and the two published tiers are in [README.md](README.md#thresholds).
These numbers are information, and the bounds named below opened and closed doors only until
[ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md) retired them; the sections keep the words of their day.
The current record, measured at `80cf76c` on the laptop reference machine, is inside Tier A's values. The
October 10 record is inside them on the desktop. The laptop runner has been the reference
machine since
[ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
and G-028's declaration there read Tier A's cold open against 7.41 s
([ADR-0172](../../docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)).
A complete current 1M-line record still awaits an uncontended host; the October 9 record at
the tag retains its edit, completion and rename results above Tier B's values. No measurement declares
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
held; a declaration does, and the release delegate
[ADR-0167](../../docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md)
names declared it held at `80cf76c` on the candidate record below
([declaration](../../docs/declarations/m1.md)).

## Candidate 80cf76c on the laptop reference machine

The M1 candidate `80cf76c5a08f1883b03ecf58830ef476187fe1a0` was measured on the laptop
reference machine on 2026-10-29 for [G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)'s
Tier A and for [G-031](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)'s
paired latency, from one run. Tier A's cold-open bound on this machine is 7.41 s
([ADR-0172](../../docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md));
every other bound is the published one. This record does not declare a roadmap row held.

Host: the laptop reference machine, LMDE 6 (Linux 6.1), Intel Core i7-10510U (4 cores, 8 logical
processors), 31 GB, `rustc 1.97.1`, release profile, PowerShell 7. Procedure
([ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md)):
the benchmark binary was built first; the run then waited until no build, test or benchmark
process ran and the one-minute load average was under 0.3 (it was 0.01), then
three minutes more. `benchmarks/scale/run.ps1 -Lines 10000,100000` ran from 16:59:30 to
17:03:03 UTC, so the regular 100K run follows the 10K one. It wrote its record outside the
tree, from a worktree that was clean before and after, with the repository's Actions runner
stopped and no other job on the laptop. The runner does not establish a quiet host; this
procedure does.

| Regular 100,885 lines | Cold (s) | No-op (ms) | Edit (s) | Hover (ms) | Completion (s) | Rename (s) | Cancellation answer (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Tier A bound | under 7.41 | under 10 | under 1 | under 10 | under 5 | under 5 | under 5 |
| `80cf76c`, laptop | 7.246 | 1.723 | 0.747 | 1.061 | 1.542 | 4.143 | 0.111 |
| `0476ae39`, laptop, settled | 6.957 | 1.733 | 0.562 | 1.118 | 1.507 | 3.674 | 0.106 |
| `0476ae39`, desktop | 4.691 | 1.121 | 0.385 | 0.694 | 1.162 | 2.552 | 0.201 |

Against `0476ae39` measured the same way on the same machine, the candidate's one-token edit
takes 1.33 times as long and its rename 1.13 times as long; both are
within their bounds. The desktop row shows the host gap ADR-0172 scales for.

| Shape | Actual lines | Cold (s) | Edit (s) | Completion (s) | Rename (s) | Peak working set (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| regular | 10,093 | 0.734 | 0.113 | 0.182 | 0.401 | 92.2 |
| regular | 100,885 | 7.246 | 0.747 | 1.542 | 4.143 | 754.0 |
| irregular | 101,916 | 7.952 | 0.800 | 1.634 | 7.702 | 891.9 |
| holes | 101,045 | 7.899 | 1.757 | 1.680 | 4.224 | 911.3 |
| selfhost | 2,473 | 0.302 | 0.048 | 0.041 | 0.079 | 31.5 |

Only the regular shape at 100K lines is held to Tier A; the other rows are observations.

The G-031 pairing comes from the same run: `expectedType` and `prefixTypability` sampled
alternately at one between-token argument position, as
[README.md](README.md#what-runs) describes `prefix_pairing`. The bound is a `prefixTypability`
p50 within twice the `expectedType` p50.

| Workload | Actual lines | `expectedType` p50 (ms) | `prefixTypability` p50 (ms) | p50 ratio | Within twice |
| --- | ---: | ---: | ---: | ---: | --- |
| regular | 10,093 | 179.947 | 202.466 | 1.125 | yes |
| regular | 100,885 | 1609.055 | 1788.375 | 1.111 | yes |
| compiler rehearsal | 2,473 | 39.251 | 43.940 | 1.119 | yes |

This establishes Tier A's seven bounds at regular 100K lines and G-031's pairing at regular 10K,
regular 100K and the compiler rehearsal, on one
machine, from one sample each. It does not establish a result at 1M lines, any other machine, or run-to-run variance. The earlier development
pairings (`6fd674af`, `92df1e52`, `1836dc59`, `b378ffef`) are not evidence at this
revision.

The retained record, at the evidence tag, is `benchmarks/scale/gate-2026-10-29.json` (SHA-256
`25737789c5a0e3d94faaad052c8dfa60bc7857618711063b7cb26ace8ed9bc16`; release binary SHA-256 `8b7c9fedaa4c16687879497197f145927709b4f82783f0d7383270bec837755b`).

## 2026-10-29: the laptop runner's host ratio

[ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md)
made the laptop runner the reference machine. Its first Tier A run, of the candidate
`52e456e2` on 2026-10-29, met every Tier A bound but the 5 s cold open: regular 100K opened
in 7.330 s (external record `quiet-52e456e2/scale/gate-2026-10-29.json` on the laptop,
SHA-256 `c46d56387ab16569af1863a0d6e3b1a200848656b784a8387a6f52c2f82b78cc`). So the
desktop's revision `0476ae39` was measured again on the laptop, and the ratio of the two
cold opens re-bases that bound to 7.41 s on the laptop
([ADR-0172](../../docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)).
This record does not declare a roadmap row held.

Host: the laptop reference machine, LMDE 6 (Linux 6.1), Intel Core i7-10510U (4 cores, 8 logical
processors), 31 GB, `rustc 1.97.1`, release profile, PowerShell 7. The desktop record states
"Idle at start after a sustained settle interval", so the laptop run started the same way:
with the benchmark already built, it waited until no build, test or benchmark process ran
and the one-minute load average was under 0.3, then three minutes more. It ran
`-Lines 10000,100000`, so the regular 100K run follows the 10K one, as it does in the
candidate run. It ran from
14:54:06 to 14:55:57 UTC from a worktree that was clean before and after, with no other job
on the laptop.

| Regular 100,885 lines at `0476ae39` | Cold (s) | No-op (ms) | Edit (s) | Hover (ms) | Completion (s) | Rename (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| desktop, 2026-10-10 | 4.691 | 1.121 | 0.385 | 0.694 | 1.162 | 2.552 |
| laptop, 2026-10-29 | 6.957 | 1.733 | 0.562 | 1.118 | 1.507 | 3.674 |
| laptop over desktop | 1.483 | 1.546 | 1.459 | 1.611 | 1.296 | 1.440 |

The cold-open ratio, 6.957065999 s over 4.691174300 s, is 1.48301; 5 s times that ratio is
7.4151 s, published as 7.41 s. The laptop record is
[gate-2026-10-29-0476ae39.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-29-0476ae39.json) (SHA-256
`2710a88c15b3b4f89f162aa354bd35eb51bf62f124f72140300ed83ca0570193`); the desktop record is
the one of 2026-10-10 below. An earlier laptop sample of `0476ae39`, started at 11:49:23 UTC
the moment the candidate's run ended and without a settle interval, opened in 7.301 s; it
is not used because its conditions were not the desktop record's (external record
`quiet-52e456e2/ratio/gate-0476ae39-2026-10-29.json` on the laptop, SHA-256
`986a5b8d13fbece5379aa8f191f8c6f42f4c4250c130c70080e8a0682691ebcd`).

## 2026-10-10: current compiler matrix

The clean compiler at `0476ae39` meets every Tier A bound at regular 100K lines. The
regular, irregular, typed-hole and self-hosting workloads each completed eight repeated
edits and all 32 responses from four clients. The strict gate applies to the regular
shape; the other three retain wider-shape observations. A complete current Tier B run
remains due. This record does not declare a roadmap row held.

Host: Windows 11 (10.0.26200), Intel Core i7-13700KF, 24 logical processors, `rustc
1.97.1`, release profile. The coordinator observed an idle host before the build and no
foreign `xtask` process during the build or measurements. These host observations and
coordinated scheduling do not establish general latency guarantees.

| Shape | Actual lines | Cold (s) | Edit (s) | Completion (s) | Rename (s) | Peak working set (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| regular | 100,885 | 4.691 | 0.385 | 1.162 | 2.552 | 683.8 |
| irregular | 101,916 | 4.668 | 0.397 | 1.087 | 4.952 | 779.1 |
| holes | 101,045 | 4.645 | 0.999 | 1.048 | 2.579 | 804.3 |
| selfhost | 2,376 | 0.152 | 0.019 | 0.021 | 0.038 | 30.9 |

| Regular workload | No-op (ms) | Hover (ms) | Cancellation answer (ms) |
| --- | ---: | ---: | ---: |
| 100,885 lines | 1.1208 | 0.6942 | 0.2007 |

At regular 100K, a one-token edit executes one inference, linearity, effect, reachability
and determinism body result and validates 16,806 reused results in each phase. Their
actual immutable owners retain 16,806 identities and replace one. All 5,607 nominal
channel-shape owners remain unchanged. Complete fresh-batch comparisons remain the
semantic acceptance evidence; latency counters do not replace them.

The eight distinct-source repeated edits range from 0.4151775s to 0.4273773s. The
nearest-rank p50 is 0.4185284s; p95 and p99 both select the observed maximum,
0.4273773s. Four clients completed 32 responses in 22.0049ms of wall time. The raw
record separates submission backpressure, queue, service and response intervals; the
session owner serves compiler requests serially.

The retained Tier A matrix is [gate-2026-10-10.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-10.json) (SHA-256
`79a3a57a226031d40473473b4599e0fb1065671129c5794df7c4e03128409371`), and its
qualification disposition, which states the host conditions, is
[gate-2026-10-10-disposition.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-10-disposition.json) (SHA-256
`98ef680484a236bd90a937f4d89aad366669eec4b27ae6b49181e3d895cbcbdb`).
The production release binary SHA-256 is
`55260107136956d05cbf610e00f4b0ba106a910136913c3002ff94a5afaf4609`.
Every before/after input snapshot matched, source inputs stayed unchanged and the
working tree stayed clean. Earlier contended and preparation-refused attempts remain
separate non-qualifying records.
