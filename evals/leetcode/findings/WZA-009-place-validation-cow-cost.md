# WZA-009: tree place validation retains an unnecessary mutation alias

Status: repaired in `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4`, with counter, ownership,
full Rust-gate and original-workload verification. Owner: G-028 runtime cost and G-056
algorithm acceptance; those broader gates remain separate. The defect was confirmed at
clean `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd`.

The [retained counter investigation](../../../docs/research/artifacts/minstack-cost-4c6a214/report.json)
separates this cost from [generic resource classification](WZA-008-generic-copy-cleanup-cost.md).
With the helper specialized to `List<Entry>`, the tree walker still performs N list
clones while the VM performs none. A fill-only control has zero list clones on both
backends; filling and draining the same unique list causes one tree clone per pop.

At the affected revision, `ReceiverPlace` and `ArgPlace` validated a place by matching
`read_place` and advancing dispatch inside the successful arm. That read clones a
representation handle. For zero-argument `pop`, mutation happened before the match
temporary was dropped. The extra live handle made a unique guest list appear shared.
Draining lengths N through 1 accounted for `N(N+1)/2` unnecessary retained entries.

The repair ends the validation read before advancing dispatch, preserving evaluation
and error order. The internal handle is released without consuming the guest value or
running guest resource cleanup. Positive tests retain real alias snapshots and
intentional COW; unique fill/drain workloads now have zero clones. The
[retained repair evidence](../../../docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md)
includes six focused regressions, exact source overlays, and clean isolated and combined
full Rust gates with 1,466 and 1,475 passes respectively.

All twelve diagnostic executions passed with the source and original audit file
unchanged. Raw commands, outputs, source hashes and binary identity are retained. The
dev-profile counters establish this cost. The later
[full original-workload run](../results/runtime-owner-lc0155-2026-09-05.json) passes all
five Min Stack tests on both backends at the original 120-second process budget; the
subsequent [72-file run](../results/runtime-owner-reviewed72-2026-09-05.json) also passes.
Both use the attested release compiler at `1c23e98` plus its recorded two-file CLI
overlay. Only the source verification header changed; all declarations, assertions and
workload bytes remain intact. Earlier timeouts remain separate historical observations.
Concurrent timings establish no benchmark speedup or sole-cause latency attribution.

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **dissolved.** The repair commit `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4` is
an ancestor of base `0f3049a8c149f1836d155b65c61dc30cc08022ca`. This record names
ROADMAP rows G-028 and G-056 as owners; both remain open for their broader gates.

The [crucible run](../results/crucible-0f3049a.json) built the release binary from the
clean base (SHA-256 `d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`).
It passes the unchanged original Min Stack workload, `problems/lc0155_min_stack.wzi`,
at the 120-second process budget. All five tests pass on each backend: VM 1.42 s, tree
walker 3.49 s, exit 0 for all four processes. The tree walker used to time out on this
workload. That run's command was:

```sh
py -3.12 evals/leetcode/harness/run_suite.py --build --timeout 120 --output evals/leetcode/results/crucible-0f3049a.json
```

The clone counts came from the dev-profile `text_bench` counter driver. The
[counter rerun](../results/text-bench-0f3049a.md) builds that driver from clean `0f3049a`
(SHA-256 `ebcecc66ad541827b5ade62b527b804ea89604f26cb2ef038d0ffd91d40793d1`) and passes all
twelve retained workloads with the expected output; its
[raw record](../results/text-bench-0f3049a.json) keeps every command and counter. Neither
backend makes a list clone in any of the twelve runs. At 1,000 push/pop pairs that matches
the repair evidence, which states no clone count for the larger sizes or the controls. The
tree walker records 86,016, 172,016 and 344,016 retains at 1,000, 2,000 and 4,000 pairs,
matching the repair evidence's `86N + 16`. This verdict rests on those counts, which agree
with the repair evidence, together with the repair commit and the full-workload pass. VM
retains in the same rerun disagree with the repair evidence; [WZA-008](WZA-008-generic-copy-cleanup-cost.md)
records that disagreement, which concerns no clone count. Elapsed times were measured under
concurrent host load and are not a benchmark.
