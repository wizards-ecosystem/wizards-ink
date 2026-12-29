# Memory results

This run measured the native engine retired by [ADR-0236](../../docs/decisions/0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md). Earlier runs and raw records are at the
[evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/RESULTS.md).

## Candidate 80cf76c on the laptop reference machine

**On the laptop reference machine, `cow_unique` and `green_fanout` are above 1.5 times Go in both samples, and the other five rows are below it.** These numbers are information
([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)); 1.5 was the project's bound when they were taken, under the ADR-0163 memory gate, and it was not held. Two quiet-host samples of five, retained at the evidence tag in
`benchmarks/memory/gate-2026-10-29.json` (SHA-256 `548b172354f9b3f0a4ae71c94bb4b9fa4fa6525d6991dd228c09d021b98c41b8`) and
`benchmarks/memory/gate-2026-10-29-second.json` (SHA-256 `ea66db3137e3965499c496f8bbb909ec0b1e4cb7fe2d0eedb6e1224b1bccc694`), measured on
2026-10-29 by `pwsh benchmarks/memory/run.ps1 -Samples 5 -RequireGate -GoExe go1.27.0`, a flag ADR-0176 removed, at
`80cf76c5a08f1883b03ecf58830ef476187fe1a0`. The second sample is the measurement
[ADR-0163](../../docs/decisions/0163-a-scope-owns-its-childrens-leftover-results.md)
asks to re-run before any change when a row moves past its bound. This record does not declare a
roadmap row held, and no M1 row or stage took the bound as its acceptance.

Host: the laptop reference machine, LMDE 6 (Linux 6.1), Intel Core i7-10510U, 31 GB, `rustc 1.97.1`,
Go 1.27.0, PowerShell 7, release profile. Procedure
([ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md)):
the Wizzy runner was built first; each sample then waited until no build, test or benchmark
process ran and the one-minute load average was under 0.3, then three minutes more, with the
Actions runner stopped. Sample 1 was taken at 17:07 UTC, before the retention soak; sample 2
at 18:50 UTC, after it. Each record was written outside the tree, from a worktree that was
clean before and after.

| Workload | Wizzy native, sample 1 (ms) | Go, sample 1 (ms) | Ratio, sample 1 | Ratio, sample 2 | Against the retired 1.5× bound | 2026-09-28 desktop ratio |
| --- | ---: | ---: | ---: | ---: | --- | ---: |
| recursive allocation churn | 4.539 | 5.300 | 0.856× | 0.876× | below | 0.919× |
| unique COW mutation | 1.459 | 0.611 | 2.389× | 2.493× | above | 1.163× |
| shared COW mutation | 2.687 | 5.943 | 0.452× | 0.466× | below | 0.393× |
| 100k green-thread fan-out | 89.344 | 58.969 | 1.515× | 1.509× | above | 0.757× |
| one-million-node deep drop | 8.059 | 31.521 | 0.256× | 0.252× | below | 0.158× |
| same-frame reuse | 20.701 | 22.258 | 0.930× | 0.893× | below | 1.373× |
| list/map churn | 3.755 | 3.702 | 1.014× | 1.017× | below | 0.953× |

Guest counters against the 2026-09-28 record are unchanged except in two rows:
`alloc_churn` makes 409,200 fewer retains and as many fewer releases, and `green_fanout`
makes 100,000 more of each, the one retain and release per task ADR-0163 adds, and its
pooled peak is one lower. The counters
added since that record read zero, except `green_fanout`'s 200,000 crossing copies, two per
task.

**Why the laptop differs from the desktop.** A diagnosis on 2026-10-29 ran the same harness on the
owner's desktop (Intel Core i7-13700KF), on Windows 11 and in WSL Linux, unpinned. Its figures are
retained as stated here at the
[evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/RESULTS.md),
and its per-run samples are not published. The gaps follow the CPU,
not the OS: Linux on the desktop is as fast as or faster than Windows for both rows.

- **`cow_unique`.** The candidate regressed it on the desktop too: 0.440 ms at `bd730d66` against
  0.613 ms (ratio 1.168 to 1.623). The cause is `e99d931a` (2026-10-03), whose per-write uniqueness
  check puts a helper call inside the guarded loop, so the loop counter, limit, total and fuel live
  in stack slots; removing the check measured 0.48 ms. The laptop's Skylake-family core magnifies
  it, because store-to-load forwarding costs it about 4 to 5 cycles and the layout of the loop's
  jumps hits the JCC erratum. So 2.4 here is the candidate's regression on a core that pays more
  for spills.
- **`green_fanout`.** The 2026-09-28 desktop record ran with the driving shell pinned to one CPU,
  which slows Go by 30 to 50 percent and Wizzy by 2 to 3 percent; unpinned, `bd730d66` measures
  1.023 there, not 0.757. The candidate measures 1.116 to 1.150 on Windows and 0.97 to 1.07 on WSL
  Linux, and 1.39 on the E-cores alone, close to the laptop's 1.51, so the laptop figure is mostly
  its core's lower IPC across about 500 ns of instructions per task. About 80 ns per task were
  added since `bd730d66`, of which ADR-0163's extra retain and release is at most about 20 ns.

The fixes the diagnosis ranks (checking uniqueness once per guarded region, measured at about
25 percent, and padding jumps and aligning JIT functions in Cranelift) are post-M1 work.

This record establishes the seven ratios for one candidate on one machine. It does not show
that Wizzy is faster or slower than Go in general, and it says nothing about variance. ADR-0176
answers whether the bound is per host: there is no bound. ADR-0163 stays as written, and its
revisit clause reads a measurement.
