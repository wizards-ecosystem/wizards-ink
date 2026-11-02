# Memory gate results

## Candidate 80cf76c on the laptop reference machine

**The ADR-0163 gate is not held on the laptop reference machine: `cow_unique` and `green_fanout` exceed 1.5 times Go in both samples.** Two quiet-host samples of five, retained in
`benchmarks/memory/gate-2026-10-29.json` (SHA-256 `548b172354f9b3f0a4ae71c94bb4b9fa4fa6525d6991dd228c09d021b98c41b8`) and
`benchmarks/memory/gate-2026-10-29-second.json` (SHA-256 `ea66db3137e3965499c496f8bbb909ec0b1e4cb7fe2d0eedb6e1224b1bccc694`), measured on
2026-10-29 by `pwsh benchmarks/memory/run.ps1 -Samples 5 -RequireGate -GoExe go1.27.0` at
`80cf76c5a08f1883b03ecf58830ef476187fe1a0`. The second sample is the measurement
[ADR-0163](../../docs/decisions/0163-a-scope-owns-its-childrens-leftover-results.md)
asks to re-run before any change when a row moves past its bound. This record does not declare a
roadmap row held, and no M1 row or stage takes the gate as its acceptance.

Host: The-Wizards-Wand, LMDE 6 (Linux 6.1), Intel Core i7-10510U, 31 GB, `rustc 1.97.1`,
Go 1.27.0, PowerShell 7, release profile. Procedure
([ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md)):
the Wizzy runner was built first; each sample then waited until no build, test or benchmark
process ran and the one-minute load average was under 0.3, then three minutes more, with the
Actions runner stopped. Sample 1 was taken at 17:07 UTC, before the retention soak; sample 2
at 18:50 UTC, after it. Each record was written outside the tree, from a worktree that was
clean before and after.

| Workload | Wizzy native, sample 1 (ms) | Go, sample 1 (ms) | Ratio, sample 1 | Ratio, sample 2 | 1.5× gate | 2026-09-28 desktop ratio |
| --- | ---: | ---: | ---: | ---: | --- | ---: |
| recursive allocation churn | 4.539 | 5.300 | 0.856× | 0.876× | held | 0.919× |
| unique COW mutation | 1.459 | 0.611 | 2.389× | 2.493× | not held | 1.163× |
| shared COW mutation | 2.687 | 5.943 | 0.452× | 0.466× | held | 0.393× |
| 100k green-thread fan-out | 89.344 | 58.969 | 1.515× | 1.509× | not held | 0.757× |
| one-million-node deep drop | 8.059 | 31.521 | 0.256× | 0.252× | held | 0.158× |
| same-frame reuse | 20.701 | 22.258 | 0.930× | 0.893× | held | 1.373× |
| list/map churn | 3.755 | 3.702 | 1.014× | 1.017× | held | 0.953× |

Guest counters against the 2026-09-28 record are unchanged except in two rows:
`alloc_churn` makes 409,200 fewer retains and as many fewer releases, and `green_fanout`
makes 100,000 more of each, the one retain and release per task ADR-0163 adds, and its
pooled peak is one lower. The counters
added since that record read zero, except `green_fanout`'s 200,000 crossing copies, two per
task.

**Why the laptop differs from the desktop.** A diagnosis on the owner's desktop ran the same
harness on Windows and in WSL Linux, unpinned (`memory-diagnosis.md` in the private records,
`.github-private/records/wizards-ink/2026-10-28-m1-completion/`, SHA-256
`32438bbf84c174ca787f9975578a06127adc188fe37267634febcc5ee3791faf`). The gaps follow the CPU,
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

This record establishes the seven ratios for one candidate on one machine and that the ADR-0163
gate is not held on the reference machine. It does not show that Wizzy is faster or
slower than Go in general, and it says nothing about variance. Whether the gate is a per-host
gate, and whether ADR-0163 is revisited, are the owner's decisions.

## Source-bound run, 2026-09-28 (schema 3)

**All seven rows hold on the final tree.** Five samples, retained record in
[gate-2026-09-28.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-28.json), measured at `2026-09-28T02:46:39.9969052Z`
by `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate`, which exited 0. Its SHA-256 is
`157a7e5f047166a56dd2992236f791859c45d5499378ff05188c4b1e41a1296b`.

The run measured the clean integration tree at
`bd730d66b7767a31193ef8fb1f36880f8d810fb0`, which carries the native-cost change with its
stack-bounds fix, the native-correctness repairs and salsa 0.28.5; the Wizzy runner the
record hashes (`8b21ec08...a6bae7`) was built from that tree. The machine was quiet: no cargo or rustc process, WSL idle (load 0.26, no model server), the
driving PowerShell pinned to affinity `0x4`, CPU at 0 to 1% before and after. This is the
final-tree run the 2026-09-27 entry said was owed.

| Workload | Wizzy native | Go | Ratio | 1.5× gate | 2026-09-02 ratio |
| --- | ---: | ---: | ---: | --- | ---: |
| recursive allocation churn | 2.260976 ms | 2.461016 ms | 0.919× | pass | 0.802× |
| unique COW mutation | 0.464554 ms | 0.399350 ms | 1.163× | pass | 1.260× |
| shared COW mutation | 1.473965 ms | 3.750275 ms | 0.393× | pass | 0.363× |
| 100k green-thread fan-out | 58.895220 ms | 77.752950 ms | 0.757× | pass | 0.895× |
| one-million-node deep drop | 3.004928 ms | 18.994392 ms | 0.158× | pass | 0.226× |
| same-frame reuse | 9.834634 ms | 7.163837 ms | 1.373× | pass | 1.284× |
| list/map churn | 1.813087 ms | 1.903003 ms | 0.953× | pass | 1.282× |

The machine and toolchains are the 2026-09-27 entry's. Every guest counter equals the
2026-09-27 record's, row by row, so nothing between `eabd06d` and `bd730d6` changed a guest
counter these workloads observe.

## Source-bound run, 2026-09-27 (schema 3)

**All seven rows hold.** Five samples, retained record in
[gate-2026-09-27.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-27.json), measured at `2026-09-27T14:43:53.8402417Z`
by `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate`, which exited 0. Its SHA-256 is
`66923ce7d0b0d19df6cd785d37ee2b4262715bf6d745d82afca84da863d962ab`.

The run measured the native-cost change at `eabd06decdd39427fa4a2e6d3744e8ca1f65481d`,
before that change's stack-bounds fix ([its implementation
record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md)). The integrator ran it from a
`git archive` copy of `eabd06d` inside the integration worktree, so the record's
`repository` field names that worktree's clean commit `f1682fd`, not the tree measured; the
Wizzy runner the record hashes (`7f81c4e9...f08fe9`) was built from the `eabd06d` copy. The
machine was quiet: no cargo or rustc process, WSL idle, the driving PowerShell pinned to
affinity `0x4`. The integration head `f1682fd`, without the change, failed four rows in
the same session. The session's gate records, logs and runner hashes are retained outside
the tree in the round-2 task record's `b1-measurements/quiet-gates-2026-09-27/`.

| Workload | Wizzy native | Go | Ratio | 1.5× gate | 2026-09-02 ratio |
| --- | ---: | ---: | ---: | --- | ---: |
| recursive allocation churn | 2.134883 ms | 2.265336 ms | 0.942× | pass | 0.802× |
| unique COW mutation | 0.451045 ms | 0.375372 ms | 1.202× | pass | 1.260× |
| shared COW mutation | 1.476686 ms | 3.615114 ms | 0.408× | pass | 0.363× |
| 100k green-thread fan-out | 58.683560 ms | 72.445175 ms | 0.810× | pass | 0.895× |
| one-million-node deep drop | 3.015298 ms | 18.837514 ms | 0.160× | pass | 0.226× |
| same-frame reuse | 9.774296 ms | 7.050880 ms | 1.386× | pass | 1.284× |
| list/map churn | 1.764077 ms | 1.852541 ms | 0.952× | pass | 1.282× |

The machine and toolchains are the 2026-09-02 record's: Windows 10.0.26200 x64, 13th Gen
Intel Core i7-13700KF, `rustc 1.97.1 (8bab26f4f 2026-07-14)`, `cargo 1.97.1 (c980f4866
2026-06-30)` and `go version go1.27.0 windows/amd64`. Every guest counter equals the
2026-09-02 record except the ones the 2026-09-23 entry lists: the deferred-drop turn
accounting ADR-0140 changed, and `green_fanout`'s `peak_pooled` of 39 against 40.

A quiet interleaved wall-clock run in the same session put `eabd06d` at `12e1564`'s cost on
every row except `green_fanout`, 15% above; the native-cost record carries that gap as a
follow-on item. The final tree, with the stack-bounds fix, still owes one quiet gate run
of its own.

On 2026-10-01: that run was made on 2026-09-28, and it is the entry above.

## Refused run, 2026-09-22 (no record)

**The runner refused the gate before any timing, and the refusal predates the change it
was run for.** `./benchmarks/memory/run.ps1 -Samples 5 -RequireGate -Out
benchmarks/memory/gate-2026-09-22.json`, on the clean tree at `1a5c92b` (the native sign
analysis change, [its implementation
record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/nonnegative-analysis-review-2026-09-19.md#implementation-record-2026-09-22)),
stopped at `alloc_churn` sample 1 with the Wizzy runner's own
`instrumented execution changed benchmark output`. No JSON exists for this run, and this
entry retains the refusal rather than a table, because a refused gate is a result.

What was established, on Windows 10.0.26200 x64 with the same toolchains as the
2026-09-02 record, in local runs whose logs were not retained:

- `alloc_churn` prints `7060302700` on the VM and in the counted run, where tracking
  disables the native tree arena tier, and `5116105088` on the arena tier. No test in
  the suite compares a memory workload's native output with the VM's; only this runner
  does, and it had not been run since 2026-09-02.
- The refusal is identical on the base commit `61e2335` and on `e912df1`, the last
  full-suite-green `main`. A first-parent bisection of `12e15648..e912df1`, building each
  commit's own `memory_bench`, names `583a4a2` (2026-09-05, "Implement declared guest-call
  budgets and native continuations") as the first bad commit; `03bca09` before it agrees.
- Three rounds of depth 10 already disagree (`2619903` against `1397080`): the third
  round contributes its root value `3` alone. Two rounds agree, and the shapes that fail
  track cumulative work, not one tree.
- With the VM's fuel quantum (`FUEL` in `vm/exec.rs`) raised so the native chain never
  yields, every shape agrees, including the full workload; lowered to 7, so that the
  chain yields constantly, every shape agrees as well. The failure needs the default
  quantum's sparse yields. The work that differs with the quantum is the scheduler's turn
  between two native slices, which drains earlier rounds' dead trees while a live tree
  sits in the same arena; that overlap is the likely mechanism and is not confirmed. The
  fuel runs point to the direct call chain's yield-and-resume path as the place of the
  defect; that is an inference from them, not an established cause, and the change under
  test does not touch that path.

The change under test still compiles all seven workloads natively with
`require_native_hot_paths` held (`memory_workloads_compile_natively_with_hot_paths` in
`crates/wizc/src/native.rs`), and its `NativeProgram::compile` timings are in the
implementation record. The 2026-09-02 record below stays the last retained gate.

## Source-bound run, 2026-09-23 (schema 3)

**Every output equals its reference and the instrumented check passes, and four rows miss
the 1.5× threshold.** Five samples, retained record in
[gate-2026-09-23.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-23.json), measured at `2026-09-23T17:21:50.6917341Z`
from clean commit `b3a2f790a07bda0b3a34ae37c1ff06e1c12d343c` and tree
`3bf37af5ad581d99237067e142d756930d83f895` by `./benchmarks/memory/run.ps1 -Samples 5
-RequireGate -Out benchmarks/memory/gate-2026-09-23.json`, which exits 1 because the gate
does not hold. Its SHA-256 is
`c76ebdd961f2694c8962e2ee9d54ec6aef0c97708ac34a2bf7a38f205c5acd70`.

This run establishes the cause of the refused run above and supersedes that entry's
"likely mechanism" line. [The native yield record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-yield-2026-09-23.md)
traces the wrong `alloc_churn` answer to a native tree proof that trusted a call result
across a scheduler yield. It also covers the arena that a resumed continuation did not
keep, the repair of both, and the tests.

| Workload | Wizzy native | Go | Ratio | 1.5× gate | 2026-09-02 ratio |
| --- | ---: | ---: | ---: | --- | ---: |
| recursive allocation churn | 87.864066 ms | 5.820927 ms | 15.095× | miss | 0.802× |
| unique COW mutation | 1.995430 ms | 0.803069 ms | 2.485× | miss | 1.260× |
| shared COW mutation | 3.211674 ms | 7.494767 ms | 0.429× | pass | 0.363× |
| 100k green-thread fan-out | 458.881800 ms | 84.499466 ms | 5.431× | miss | 0.895× |
| one-million-node deep drop | 5.695972 ms | 20.933650 ms | 0.272× | pass | 0.226× |
| same-frame reuse | 13.086685 ms | 8.342023 ms | 1.569× | miss | 1.284× |
| list/map churn | 3.451487 ms | 2.798458 ms | 1.233× | pass | 1.282× |

The run used the same machine and toolchains as the 2026-09-02 record: Windows
10.0.26200 x64, 13th Gen Intel Core i7-13700KF, `rustc 1.97.1 (8bab26f4f 2026-07-14)`,
`cargo 1.97.1 (c980f4866 2026-06-30)`, and `go version go1.27.0 windows/amd64`. Other work
shared the machine during the run, and Go's own medians rose with it. Go's `alloc_churn`
median is 5.821 ms here, against 2.559 ms on 2026-09-02. The ratios carry that load, so
they are source-bound evidence from one machine, not a general speed claim.

**This change moved `alloc_churn`, and repaired `deep_drop`, which the base could not
run.** The table below gives interleaved medians of five samples
each, taken on 2026-09-24 with the base runner at `1458d1c` and the gated runner at
`b3a2f79` alternating per round:

| Workload | Base `1458d1c` | This change | Base output |
| --- | ---: | ---: | --- |
| recursive allocation churn | 1128.562900 ms | 73.691775 ms | `5116105088`, wrong |
| unique COW mutation | 1.627693 ms | 1.617755 ms | matches |
| shared COW mutation | 2.578485 ms | 2.514136 ms | matches |
| 100k green-thread fan-out | 391.594800 ms | 400.243000 ms | matches |
| one-million-node deep drop | not run | 6.878121 ms | not run |
| same-frame reuse | 17.952478 ms | 18.438042 ms | matches |
| list/map churn | 3.918825 ms | 4.174023 ms | matches |

The committed runner refuses `alloc_churn` at the base. The base runner used here
therefore carries one uncommitted change: it prints its report even when the counted run
disagrees. The native `deep_drop` becomes quadratic at the base after its first yield (the
native yield record has the scaling). Its million-node run was observed not to finish
within 240 s at `61e2335`, with no log retained, so it was not run at `1458d1c`. The other
five rows are unchanged within this session's noise. The `deep_drop` repair therefore
rests on that unretained non-finish, the unretained scaling table in the native yield
record, and the record's retained debug-build control. The interleaved log and its script
are retained outside the tree in the round-2 task record's `evidence-native-yield/`
directory.

**This entry does not attribute the four rows outside 1.5×.** What predates this change,
row by row:

- Unique COW mutation, 100k green-thread fan-out and same-frame reuse run equal at the base
  and at this change in the interleaved table above, so their gap predates it.
- Recursive allocation churn: before the repair, at `61e2335`, the native `alloc_churn` was
  observed to run in 42 to 43 ms per iteration when the scheduler quantum was raised so
  that nothing yields; that observation's log was not retained. The 2026-09-02 record has
  2.051 ms, and this change measures 73.7 ms interleaved and 87.9 ms here, so the
  observation covers about half of the gap. No retained measurement isolates the rest,
  including the cost of yields or of this repair.

Every guest counter equals the 2026-09-02 record except the deferred-drop turn accounting,
which [ADR-0140](../../docs/decisions/0140-teardown-retires-through-bounded-synthetic-turns.md)
changed when teardown began retiring through bounded synthetic turns:

- In `alloc_churn`, `green_fanout` and `deep_drop`, `unbudgeted_drained` falls to 0 and
  `deferred_turns` rises.
- In `green_fanout`, `max_deferred_batch` becomes the 256-value budget.

One other counter differs: `green_fanout`'s `peak_pooled` is 39 against 40. Matching guest
counters do not locate the cost: the native tree arena is representation storage outside
them ([ADR-0107](../../docs/decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).

## Source-bound run, 2026-09-02 (schema 3)

**All seven rows hold.** Five samples, retained record in
[gate-2026-09-02.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-02.json), measured at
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
[gate-2026-09-01.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-09-01.json), measured at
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
[gate-2026-08-31.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-08-31.json), produced from a detached clean checkout of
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
[gate-2026-08-30.json](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/gate-2026-08-30.json), SHA-256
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
