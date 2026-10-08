# Scale measurement results

Every number here is one sample from one machine, read from the retained records
beside this file. The method and the two published tiers are in
[README.md](README.md#thresholds). Nothing here declares a gate held: the 2026-09-06
record meets every Tier A bound at 100K lines and misses Tier B's edit and completion
bounds at 1M lines, and
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) is held
only when the owner declares it.

## 2026-09-06

Host: Windows 11 (10.0.26200), 24 logical processors, `rustc 1.97.1`, release profile.
Two records were kept because the first run changed the compiler.

### The first run refused two of the three sizes

[gate-2026-09-06-before.json](gate-2026-09-06-before.json), commit `32557e8` with the
benchmark uncommitted: the declared compiler limits of that commit (2^28 work, 1 GiB of
cumulative logical storage) admitted the 10K-line project and refused the 100K-line and
1M-line projects during the cold open with `compiler-budget-exceeded`, after 3.2 s and
4.4 s. A probe found the storage ceiling tripping at about 64 modules, roughly 80K
lines, and found the function-body phase growing superlinearly: 6.6 MB of logical
storage per module at 16 modules, 10.9 MB at 48. The cause and its repair are in the
[compiler-limits record](../../docs/research/compiler-budgets-2026-09-06.md); in short,
solved trait tables were keyed by the asking module and re-solved over the whole world
for every module that owned no opaque type.

### The second run, after the repair and recalibration

[gate-2026-09-06.json](gate-2026-09-06.json), the same commit with the trait-table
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

The [dated pre-checker baseline](gate-2026-10-07.json) retains all three regular sizes,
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
