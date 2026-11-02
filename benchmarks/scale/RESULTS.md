# Scale measurement results

Every number here is one sample from one machine, read from the retained records
identified with its table. An external record is identified by its path and SHA-256.
The method and the two published tiers are in [README.md](README.md#thresholds).
The current record, measured at `80cf76c` on the laptop reference machine, meets Tier A. The
October 10 record meets Tier A on the desktop. The laptop runner has been the reference
machine since
[ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
and on it Tier A's cold-open bound is 7.41 s
([ADR-0172](../../docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)).
A complete current Tier B record still awaits an uncontended host; the October 9 record
retains its edit, completion and rename misses. No measurement declares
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

Host: The-Wizards-Wand, LMDE 6 (Linux 6.1), Intel Core i7-10510U (4 cores, 8 logical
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

This establishes Tier A's seven bounds at regular 100K lines and G-031's pairing at the three
workloads the [completion order](../../ROADMAP.md#m1-completion-order) names, on one
machine, from one sample each. It does not establish Tier B at 1M lines, which gates the
Foundation Baseline, any other machine, or run-to-run variance. The earlier development
pairings (`6fd674af`, `92df1e52`, `1836dc59`, `b378ffef`) are not evidence at this
revision.

The retained record is `benchmarks/scale/gate-2026-10-29.json` (SHA-256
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

Host: The-Wizards-Wand, LMDE 6 (Linux 6.1), Intel Core i7-10510U (4 cores, 8 logical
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

## 2026-10-22: prefix-typability pairing, development runs at b378ffef

These development runs are not quiet-host qualified and qualify nothing. They sampled the
pairing at the clean compiler `b378ffef` in three runs, each alternating `expectedType` and
`prefixTypability`. They were retained outside the repository and are recorded here so the
pairing history is complete.

| Run | Workload | Actual lines | `expectedType` p50 (ms) | `prefixTypability` p50 (ms) | p50 ratio |
| --- | --- | ---: | ---: | ---: | ---: |
| a | regular | 10,093 | 209.452 | 213.602 | 1.020 |
| a | regular | 100,885 | 1756.181 | 1774.980 | 1.011 |
| a | selfhost | 2,473 | 57.005 | 52.531 | 0.922 |
| b | regular | 10,093 | 180.885 | 184.335 | 1.019 |
| b | regular | 100,885 | 2772.420 | 2856.193 | 1.030 |
| b | selfhost | 2,473 | 44.215 | 42.624 | 0.964 |
| c | regular | 10,093 | 181.327 | 201.833 | 1.113 |
| c | regular | 100,885 | 1507.222 | 1527.882 | 1.014 |
| c | selfhost | 2,473 | 44.773 | 43.367 | 0.969 |

The retained external records are kept on the laptop runner under
`archive/pc-2026-10-25/build/m1-20261015/reports/query-scale/`:
`witness-2026-10-22a.json` (SHA-256
`fc6ce66de8a81076a50859c433fccbbeb34143fe79aeda0592546ebf8606f810`),
`witness-2026-10-22b.json` (SHA-256
`d0e5053ef2fb40f89b749b6747db0d552645eb1bac73ddc537bc6b9395bd2c8b`) and
`witness-2026-10-22c.json` (SHA-256
`caca4f2153426ae693a4218ff5095ad16e34f97e585d4c1c8400fadbebe2d327`). Their host is the
owner's desktop (Windows 11, 24 logical processors), not a quiet host.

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

## 2026-10-16: prefix-typability pairing after the incremental-candidate follow-up

This development run is not quiet-host qualified either, and it qualifies nothing. It
follows a check of what each candidate re-analyzes. Against the published revision on
the session database, each of the two candidates executes inference once (the edited
body) and reuses every other definition, exactly as the `expectedType` probe does.
Preparing the second candidate from the first would therefore save no body analysis.
The skeleton candidate did re-run effect analysis for every body, because its tail hole
after an expression statement reports `unused-result` and effect results are reused only
on programs without errors. A statement-driven skeleton at `6fd674af` removed that,
leaving one effect execution per candidate, but it did not change latency. It also added
a third check on its fallback path, so it was withdrawn at `92df1e52`. Fit ranking now
runs only for holes no literal fills.

| Workload | Actual lines | `6fd674af` ratio | `92df1e52` `expectedType` p50 (ms) | `92df1e52` `prefixTypability` p50 (ms) | `92df1e52` ratio | Verdict |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| regular | 10,093 | 2.07 | 179.6 | 364.8 | 2.03 | `possible` |
| regular | 100,885 | 1.97 | 1,432.4 | 2,763.1 | 1.93 | `possible` |
| selfhost | 2,376 | 3.14 | 32.3 | 64.9 | 2.01 | `unknown` |

The ratio stays near two because each candidate pays the same fixed whole-program cost
as the single `expectedType` probe: assembly and validation of every reused result.
That cost is spent even when reuse is complete. Holding the bound with margin needs a
witness decided in one candidate check, or per-candidate preparation that costs in
proportion to the edit rather than to the program.

The retained external records are
`build/m1-20261015/reports/query-scale/dev-2026-10-16c.json` (SHA-256
`8ea5c732fcfcb03c28aa1b240d1be5f07ad90e2f0b093ab0ed0454b32d6fe091`, `6fd674af`) and
`build/m1-20261015/reports/query-scale/dev-2026-10-16d.json` (SHA-256
`ab46a27cd8a8e25748672afad9527cc46a351ccebf669c3bbb156b7a5f123b9c`, `92df1e52`, release
binary SHA-256 `b51a725bd22fc5c500561642cdd74cc60b980b17146190d1afa9ac1684f46ebd`).

## 2026-10-16: prefix-typability pairing, development run

This development run is not quiet-host qualified: other compiler builds and test
runs shared the host, and the runner does not establish host quiet. It measures the
[G-031](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
pairing and qualifies nothing; the quiet qualification is a later owner-arranged run.

Each workload sampled `expectedType` and `prefixTypability` alternately, eight times
each with a fresh published-default request, at one between-token argument position:
after `step69(` in the last function of `lib0`, and after
`Ok(answer) => lines.push(` in the rehearsal's `pipeline.transcript`. The clean
compiler was `1836dc59`, release profile, `rustc 1.97.1`, Windows 11 (10.0.26200),
24 logical processors.

| Workload | Actual lines | `expectedType` p50 (ms) | `prefixTypability` p50 (ms) | Ratio | Verdict |
| --- | ---: | ---: | ---: | ---: | --- |
| regular | 10,093 | 141.7 | 291.8 | 2.06 | `possible`, witness `" 0)\n\n}"` |
| regular | 100,885 | 1,203.2 | 2,396.4 | 1.99 | `possible`, witness `" 0)\n\n}"` |
| selfhost | 2,376 | 24.0 | 51.5 | 2.15 | `unknown`: the structural completion does not check cleanly |

The bound of twice `expectedType` holds at regular 100K and is missed at regular 10K
and on the rehearsal. The ratio follows from the mechanism: a witness costs two
whole-program candidate checks (the closed skeleton with holes, then the filled
completion), and `expectedType` costs one probe check of the same program, so
per-check overhead outside the reused definitions sets the ratio near two. Meeting the
bound everywhere needs a witness decided by one candidate check, or a second check
that costs less than the first.

The retained external record is
`build/m1-20261015/reports/query-scale/dev-2026-10-16b.json` (SHA-256
`d21f10532b3c27a3f409427e47d129be53d49e857a33ef97b4ae134adc8018de`), with its
artifacts beside it; the release binary SHA-256 is
`9488ad5dbbf8606883972e2f3195c6f1dca2c3928fdae4fa5cd3b520385c6e1e`. An earlier run at
`cdfdd5e0`, before the prefix query stopped revalidating the snapshot per hole,
recorded ratios of 2.04, 1.81 and 2.06 under heavier contention
(`dev-2026-10-16.json`, SHA-256
`4476fd37fca74221a472924d9358a739dcc846aae3390a8eb9465fdc70f33b91`).

## 2026-09-06

Host: Windows 11 (10.0.26200), 24 logical processors, `rustc 1.97.1`, release profile.
Two records were kept because the first run changed the compiler.

### The first run refused two of the three sizes

[gate-2026-09-06-before.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-09-06-before.json), commit `32557e8` with the
benchmark uncommitted: the declared compiler limits of that commit (2^28 work, 1 GiB of
cumulative logical storage) admitted the 10K-line project and refused the 100K-line and
1M-line projects during the cold open with `compiler-budget-exceeded`, after 3.2 s and
4.4 s. A probe found the storage ceiling tripping at about 64 modules, roughly 80K
lines, and found the function-body phase growing superlinearly: 6.6 MB of logical
storage per module at 16 modules, 10.9 MB at 48. The cause and its repair are in the
[compiler-limits record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md); in short,
solved trait tables were keyed by the asking module and re-solved over the whole world
for every module that owned no opaque type.

### The second run, after the repair and recalibration

[gate-2026-09-06.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-09-06.json), the same commit with the trait-table
repair and the recalibrated limits (2^32 work, 32 GiB of logical storage) uncommitted.
All three sizes open and answer every operation. Times in milliseconds unless marked.

| Lines | Modules | Source | Cold open | No-op edit | One-token edit | Hover | Completion | Format one module | Project rename |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10,093 | 9 | 149 KiB | 327 | 0.3 | 114 | 0.035 | 322 | 42 | 334 |
| 100,885 | 81 | 1.5 MiB | 3,162 | 0.5 | 884 | 0.083 | 3,202 | 41 | 3,319 |
| 1,002,500 | 796 | 14.5 MiB | 31,771 | 2.4 | 8,779 | 0.63 | 33,222 | 43 | 35,411 |

Cancellation: opening each project again on a thread and withdrawing the request after
25 ms ended the open with `compiler-cancelled` 0.29 ms, 0.22 ms and 0.40 ms after the
signal.

What the table says:

- Cold checking is linear at about 32 microseconds per line, and the whole 1M-line
  project checks in 32 s with no diagnostics.
- A no-op edit costs nothing at any size: the session recognises unchanged source.
- A one-token edit inside one function costs about 28 percent of a cold open at every
  size, and completion and rename each cost a full cold open, because a changed buffer
  re-checks the whole program. At 100K lines an edit answers in under a second; at 1M
  lines it takes 8.8 s and completion 33 s. This is the warm-edit result the roadmap
  row names: finer checker invalidation is now funded work.
- Hover and formatting one module stay fast at every size.

## Not measured in the September record

Peak resident memory, concurrent clients, latency percentiles under load, and any
project shape other than the regular generated one.

## 2026-10-07 harness checkpoint

The expanded harness retains regular, irregular, typed-hole and real self-hosting
workloads, per-edit query counts and compiler usage, repeated distinct-source edit
samples, process working-set peaks and concurrent clients of one published session.
The shared session has one owner and serializes compiler service; client queue and
response times are measured separately. This checkpoint does not establish selective
body reuse or final G-028 acceptance. Its fixed compiler base is `2ed75b2`; genuine
definition-level counters and identity snapshots await the integrated checker API.

The initial release smoke ran all four shapes with two repeated edits and two clients.
The regular, irregular and hole shapes held one library; the rehearsal was the actual
2,376-line, ten-source-file project. A later irregular smoke exercised three libraries
plus the entry: 3,807 lines, 57,897 source bytes, three clients and six successful
responses. Its process working-set peak was 45,838,336 bytes. These are measurement-path
controls under current host contention, not latency qualification. Their earlier
harness source hashes remain distinct from the subsequent baseline.

The regular 100K pre-checker baseline reached every operation with actual answers at
100,885 lines. Cold open took 6,789 ms, no-op edit 43.460 ms, one-token edit 2,086 ms,
hover 0.308 ms, completion 11,358 ms, rename 13,330 ms and cancellation response
0.068 ms. Its process working-set peak was 950,050,816 bytes. It misses Tier A cold,
no-op, body edit, completion and rename; this is an explicitly contended baseline,
not the final quiet-host result. The new harness also uses published-default requests
for all operations where the old convenience wrappers sometimes used internal
unbounded requests, so these observations do not isolate a regression since September.

The [dated pre-checker baseline](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/gate-2026-10-07.json) retains all three regular sizes,
their source and binary hashes, raw edit samples and successful concurrent responses.
This baseline checks cardinality and counts per client; the subsequent harness also
records repeat ordinals and rejects a duplicated response replacing a missing pair.
At 1,002,500 lines, cold open took 69,998 ms, no-op edit 821 ms, one-token edit
30,701 ms, hover 2.418 ms, completion 117,127 ms and rename 36,128 ms. Cancellation
responded in 0.121 ms. The whole process took 382 seconds and peaked at
6,248,869,888 bytes of working set. Tier B misses cold, no-op, body edit, completion
and rename. Both sizes satisfy the measured cancellation bound; neither meets its
full latency tier. Two repetitions establish measurement-path controls, not reliable
tail-latency estimates.

The corrected pair-validation harness also completed release smoke runs for the
irregular and typed-hole shapes at a 3,000-line target and the self-hosting project,
each with two edits and two clients. Whole-process times were 2.330, 2.119 and
1.351 seconds; working-set peaks were 54,968,320, 54,226,944 and 43,941,888 bytes.
These controls exercise the final measurement code without repeating the large run.

Both zero-budget and pre-cancelled candidates preserved the published source and
revision. The changed-effect class now adds an actual `print` operation and an `io`
declaration; downstream missing-effect diagnostics remain beside the cost. Exported
type changes also retain their diagnostic outcomes. Failed or missing answers never
enter successful latency distributions. The retained record and final integrated
qualification remain separate evidence stages.


## 2026-10-07: consumed inference evidence and editor admission

The editor now retains source-coordinate and expression/pattern range indices, validates
the complete public snapshot once per semantic projection, and prepares isolated semantic
completion and rename candidates on the same database. Publicly mutated dependencies
return `compiler-invalidated`; full-source validation remains a measured cost. The
harness consumes actual inference executions/reuses and opaque immutable result identities.
It releases its explicit identity snapshots before subsequent resident-memory observations.
Global-summary evidence and final integrated scale qualification remain outstanding.

The dated gate appends two development observations without changing its pre-checker
baseline payload. The first release smoke ran the regular, irregular, typed-hole and
self-hosting shapes with a 1,000-line target, two repetitions and two concurrent clients.
Each implementation edit executed one inference body; it reused and retained the same
216, 218, 217 and 165 result identities respectively, with one replaced result. Whole
process times were 1.104, 1.216, 1.129 and 1.017 seconds, with working-set peaks of
31,522,816, 32,083,968, 32,153,600 and 39,297,024 bytes. This run preceded the final
whole-program stale-snapshot checks. A subsequent regular smoke completed in 0.947 seconds
at 32,198,656 bytes after empty-result validation was added, but before the final
once-per-projection dependency validation. Their exact source hashes remain in the gate.
Neither observation binds the final API checkpoint or establishes a quiet-host Tier A pass.

The gate refuses missing or zero inference execution/reuse evidence and missing or empty
retained-identity evidence for the known implementation edit. Thirteen controls exercise
both tiers' semantic evidence and the duplicate client/repeat refusal. Final 10K/100K/1M
shape measurements, global semantic counters and the original mandatory latency thresholds
remain required after integration; the retained baseline misses are unchanged.

## 2026-10-09: final integrated compiler matrix

The clean compiler at `bfb8a059` meets every Tier A bound at regular 100K lines. All ten
workloads completed eight repeated edits and all 32 responses from four clients. Tier B at
regular 1M lines misses the edit, completion and rename bounds; its cold, no-op, hover and
cancellation bounds pass. This record does not declare a roadmap row held.

Host: Windows 11 (10.0.26200), Intel Core i7-13700KF, 24 logical processors, `rustc
1.97.1`, release profile. Recorded processor load was 13 percent before and 11 percent
after the matrix. These host observations and coordinated scheduling do not establish
general latency guarantees.

| Shape | Actual lines | Cold (s) | Edit (s) | Completion (s) | Rename (s) | Peak working set (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| regular | 10,093 | 0.451 | 0.098 | 0.129 | 0.271 | 81.5 |
| regular | 100,885 | 4.520 | 0.810 | 1.111 | 2.591 | 638.3 |
| regular | 1,002,500 | 50.257 | 11.993 | 15.472 | 14.382 | 5978.2 |
| irregular | 10,152 | 0.470 | 0.109 | 0.132 | 0.473 | 92.1 |
| irregular | 101,916 | 4.681 | 0.832 | 1.108 | 4.837 | 755.6 |
| irregular | 1,053,377 | 54.366 | 13.006 | 15.550 | 16.220 | 6100.5 |
| holes | 10,109 | 0.450 | 0.115 | 0.129 | 0.275 | 86.4 |
| holes | 101,045 | 4.562 | 0.993 | 1.104 | 2.596 | 681.7 |
| holes | 1,004,090 | 49.982 | 14.560 | 15.216 | 14.272 | 6463.5 |
| selfhost | 2,376 | 0.152 | 0.019 | 0.023 | 0.042 | 29.8 |

| Regular workload | No-op (ms) | Hover (ms) | Cancellation answer (ms) |
| --- | ---: | ---: | ---: |
| 100,885 lines | 1.0752 | 0.6896 | 0.1503 |
| 1,002,500 lines | 9.0033 | 6.4945 | 0.1806 |

At regular 100K, a one-token edit executes one inference, linearity, effect, reachability
and determinism body result and validates 16,806 reused results in each phase. Their
actual immutable owners retain 16,806 identities and replace one. All 5,607 nominal
channel-shape owners remain unchanged. Complete fresh-batch comparisons remain the
semantic acceptance evidence; latency counters do not replace them.

At regular 100K, eight distinct-source repeated edits range from 0.9296875s to 0.9522171s.
The nearest-rank p50 is 0.9314626s; p95 and p99 both select the observed maximum,
0.9522171s. These eight samples describe this run, not population tail latency. Four
clients completed 32 responses in 21.0301ms of wall time. The raw record separates
submission backpressure, queue, service and response intervals; the session owner serves
compiler requests serially.

The retained external matrix is
`C:\Users\isaac\Documents\wizards-ecosystem\language\wizards-ink.tasks\three-streams-2026-10-07\final-compiler-matrix-bfb8a059-20261009.json`
(SHA-256 `a43334ff3f8def37a76ba7651abc1766fd35fd99cc3ede4543ce3516a391871d`); guard
receipt SHA-256 is `8c54cbc1bc6a0d45370dd6ea27db3b099f17187833226c74e5794dd2aa4e0d73`.
Source bytes remain unchanged. Production release binary SHA-256 is
`a1e1129d2956c74d4acea6fd3a6b26f2a937443d46b71cffdb1217dffd91a460`. The coordinator
reserved a quiet window; no compiler jobs were observed before or after. The runner alone
does not establish quiet-host conditions. Peak working set describes the whole benchmark
process, not cumulative logical storage. Concurrent client requests are served serially by
the session owner.

The original 2026-10-07 gate and all earlier failed or contended development records
remain unchanged.

## Instrumented assembly diagnostics at `49c98240`

These ordinary, contended diagnostics use regular 100K input, two repeated edits and two
clients. They bind clean committed `49c98240de6f7da511b199dde10cf2ef6ae71caf` before
instrumentation. Each receipt retains exact original and instrumented source hashes,
the release binary, command and raw output hashes; restoration checks every original byte
against its committed blob and requires a clean checkout. Timers change the workload.
These runs do not qualify quiet Tier A or Tier B, and their wall times do not establish
an isolated causal speedup.

The resolver diagnostic's first edit spends 44.0144ms on body source and dependency
validation, 8.6053ms resolving projection bindings, 108.2355ms copying tables, 57.3233ms
constructing the catalog and 47.8313ms retiring temporary assembly. Dependency validity is
a 26.3892ms subset of the source/dependency bucket, not another additive bucket. Coordinate
construction is absent on this proven implementation edit. The complete edit takes
608.243ms, completion 1,320.5984ms and rename 2,794.2389ms. The receipt and raw captures
are in `build/compiler-spine-reports/projection-probe/receipt.json`.

A separate narrower diagnostic times six exclusive table categories. On its first edit,
table copying totals 146.1263ms: type maps 55.2767ms, call/name maps 30.1141ms, body/closure
maps 15.3407ms, scalar maps and the float set 16.6487ms, cleanup maps 4.0908ms, and vectors
12.4271ms. Their sum is 133.8980ms; the remaining 12.2283ms includes other table work and
instrumentation overhead. Later table totals are 124.5948ms and 121.6596ms, with type maps
47.0482ms and 45.9687ms. The receipt and raw captures are in
`build/compiler-spine-reports/table-probe/receipt.json`. Public result materialization and
retirement still require engineering; the largest category calls the existing controlled
type-copy producer.

## Instrumented catalog and type diagnostics at `83a721a8`

The next regular 100K diagnostic uses the same two repeats and two clients on clean
`83a721a80f264e2610822c78a939ea3ed9fb3a4d`, with complete request catalog preparation
timed once. Its receipt at `build/compiler-spine-reports/catalog-type-probe/receipt.json`
retains committed and instrumented sources, the binary and unchanged raw output hashes,
and verifies exact committed-byte restoration and a clean checkout. Other stream work
remains permitted. These instrumented, contended timings do not qualify either quiet tier
or establish an isolated wall-time improvement.

Catalog preparation costs 0.0028ms on the first proven implementation edit and
0.0025ms/0.0021ms on repeats; fresh or new-World construction costs about 61 to 68ms.
The first edit's table total is 258.5257ms, with repeats 161.0419ms and 148.4390ms.
The diagnostic partitions actual `Rebinding::ty` calls, which occur in several table
categories: 190,717 scalar calls, 11,302 zero-child container or nominal calls and
150 composite calls. Their first-edit times are 19.8001ms, 12.1069ms and 0.1417ms;
repeat sums are 21.2622ms and 20.3413ms. These are subsets of table work, not additive
to its categories, and the new per-call timers and counts add overhead. The type-map
category is 110.8490ms on the first edit and 66.0164ms/61.7889ms on repeats. The
surrounding map and key work therefore merits investigation before a general composite
type representation change; scalar copying already has an admitted leaf path.

The complete wall times are cold open 5.4327234s, implementation edit 0.7048981s,
completion 1.3740967s and rename 3.1056912s. The edit's real request bill is
86,568,005 work and 818,601,479 storage. Public table materialization, retirement and
the coordinated production Tier A/B matrix remain acceptance work.

## Instrumented retirement diagnostics at `2dc0fac7`

Two ordinary diagnostics bind clean `2dc0fac79cdde3f107005ec4c692f7e3755f48b0` with
regular 100K input, two repeats and two clients. Other stream work remains permitted.
Both retain original/instrumented source hashes, release binary and command hashes and
unchanged raw output, then verify every restored byte against its committed blob and a
clean checkout. These contended, instrumented runs do not qualify quiet Tier A or Tier B
or establish a production wall-time improvement.

The first receipt is `build/compiler-spine-reports/retirement-probe/receipt.json`.
A cached discarded candidate executes no compiler queries and takes 162.3299ms;
archive retirement accounts for 135.9655ms and index retirement for 14.4860ms.
The index total includes range retirement at 7.0775ms and source-index retirement at
1.9985ms; those subsets are not additive to their parent. Module copying is 0.4323ms,
index construction 1.0114ms and validation 0.4155ms. Repeated real edit preparation takes
536.9458ms and 542.5167ms, including archive retirement at 134.6209ms and 136.9965ms.
Successful paths produced no checked-result retirement timer, so this diagnostic makes
no timing claim about that boundary.

The narrower receipt is
`build/compiler-spine-reports/retirement-archive-probe/receipt.json`. It times exclusive
archive fields: bodies 110 to 119ms, lookup buckets about 1.0 to 1.1ms, shapes about
2.1 to 2.2ms and assembly inputs 21 to 26ms. Nested assembly coordinate and catalog
retirement cost about 10 to 12ms each, and bindings about 0.7 to 1.4ms; these overlap the
assembly total. The retained field timings appear in its derived `analysis.json`.
The owning scalar retirement producer removes unnecessary inspection workspaces while
retaining the complete payload bill. Public table copying and actual quiet Tier A/B
measurements remain acceptance work; these diagnostics do not refresh earlier results.

## Instrumented body-field diagnostics at `5638b00a`

The finite regular 100K diagnostic binds clean
`5638b00ad03ae63456896b8e88a9d92b7ddc7837`, two repeats and two clients. The receipt
is `build/compiler-spine-reports/body-retirement-probe/receipt.json`. It captures five
original/instrumented source hashes, then independently verifies exact committed-byte
restoration and a clean checkout. The release binary hash is
`fc0dde9b50b25ec8a6669f52c2f3184814d597697d512af6ae584f2b29f3c230`;
raw JSON is `a769e6aae27b25257de2bb3f260ebf625e528de3d73139376d520acf0265c389`
and raw stderr is `19f961e2440f7729a9a17483831a3f1785a50a6f768a3ad0ddd08f31d8a1e276`.
Build and run both exit zero, taking 74.5201s and 14.4109s. Other stream activity and
aggregate timer overhead make this contended instrumentation, not quiet qualification.

Across ten archive samples, median inference inspection is 70.1302ms. Its nested
frozen-table, projection and dependency walks take 24.1131ms, 19.7874ms and 19.3295ms;
these overlap the inference total. The exclusive span, linearity, effect, reach and
determinism fields take median 0.6333ms, 8.0570ms, 8.2974ms, 3.7538ms and 7.4339ms.
Each sample's full six-field weights conserve the complete inference payload plus
three units per 16,807 direct body occurrences for the Arc and record. Other workloads
can retain nested diagnostic body handles; every such occurrence remains billed.
The derived `analysis.json` hash is
`7e63dfdf7ce6ca0d9f800f6944cfcde86bbe8c417d79ba7d04ba79af5943d192`.

This run records cold open 4.4970s, implementation edit 0.4347s, completion 1.1401s,
rename 2.6438s, hover 0.7992ms and no-op edit 1.1246ms. Those instrumented wall values
do not qualify a production tier or establish an isolated causal speedup. The ensuing
immutable-body scalar removes repeated full-field inspection while retaining the full
normal payload charge. Public table materialization and actual quiet Tier A/B passes
remain required; the diagnostic binary must be rebuilt from production source for them.

## Instrumented post-body diagnostics at `e6df324f`

The finite regular 100K run at clean `e6df324fc47bae5eb738fe9d4dd2efc84d24a064`
uses two repeats and two clients. Its unmodified logs, source and binary hashes, and exact
four-file restoration are retained in
`build/compiler-spine-reports/post-stored-body-probe/receipt.json`. Build and run exit
zero. Other stream activity and timer instrumentation make this a contended diagnostic.

Across ten archive samples, median inspection takes 57.4177ms; the actual full normal
charge and poll take 0.0004ms. Every sample preserves its complete payload bill. Across
eight post-cold check samples, median public table production takes 127.1721ms. Its
exclusive categories include types, call/name maps, body/closure maps, scalar/float
maps, cleanup and diagnostics/bindings/holes; their totals are inside the whole producer,
not additional work outside it. These costs support the ensuing four-phase scalar
engineering and a separate prospective public table ownership change.

The diagnostic retains generated input hashes only after the run: all 81 actual files
were then copied and verified in `post-stored-body-probe/input-disposition.json` and
`retained-guest-inputs`. This establishes post-run identity, not input identity during
measurement. Actual quiet qualification must retain the guest hashes at measurement
time, rebuild a production binary and meet every unchanged Tier A/B threshold. Neither
this diagnostic nor the phase scalar mechanism qualifies a production tier.

## Input-checkpoint harness after `07a1f002`

The harness now binds generated inputs before measurement. The child completes generation,
flushes one readiness tuple and accepts the exact acknowledgment before creating a compiler
request. The coordinator retains every input path, length and SHA-256 plus verified copies
before acknowledgment, then compares the full input set and source totals afterward.
The single raw reader per pipe and independent deadline/memory sampler remain active
through the separately monitored hash/copy worker.

Ordinary focused controls are retained under `build/compiler-spine-reports/checkpoint-focused-*`.
They exercise a real small debug benchmark, malformed acknowledgments and readiness,
input changes, worker I/O and copy refusal, duplicate descriptors, capture setup failures
and bounded timeout. The initial failed smoke and protocol-fixture corrections remain
separate; CRLF protocol fixtures establish framing refusal, not duplicate detection.
The corrected escaped-descriptor fixture establishes the semantic duplicate check.
These controls qualify the harness boundary, not production latency. A fresh release
build and coordinated quiet Tier A/B matrix remain required. Before-input hashing warms
the operating system's file cache, and matching endpoint snapshots do not exclude a
transient mutation between them.
