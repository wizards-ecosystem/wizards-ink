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

## Not measured

Peak resident memory, concurrent clients, latency percentiles under load, and any
project shape other than the regular generated one.
