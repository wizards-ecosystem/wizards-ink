# WZA-008: generic Copy values incur resource-cleanup scans

Status: repaired in `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4`, with counter, ownership,
full Rust-gate and original-workload verification. Owner: G-028 runtime cost and G-056
algorithm acceptance; those broader gates remain separate. The defect was confirmed at
clean `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd`.

The [retained counter investigation](../../../docs/research/artifacts/minstack-cost-4c6a214/report.json)
uses the existing `text_bench` driver on Windows GNU in the dev profile. Twelve ordinary
diagnostic executions pass. At 1,000, 2,000 and 4,000 push/pop pairs, the VM records
5,080,008, 20,160,008 and 80,320,008 retains. These are concrete operation counts, not
controlled latency measurements or whole-file audit passes.

The resource formula preserves unknown generic parameters. At the affected revision,
runtime classification did not use the checked lexical `Copy` bound, so `List<T>` inside
`last<T: Copy>` was treated
as potentially resource-bearing. Borrowed `len` and `get` arguments are retained for
owned cleanup, whose scan visits every list entry. Changing only the helper signature
to concrete `List<Entry>` removes exactly `5N² + 3N` retains on both backends at N=1,000
and 2,000. Its body, workload and correctness assertions are identical.

The [repair evidence](../../../docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md)
retains exact source overlays and raw gates. Checked body metadata preserves closed
lexical bounds; interpreter ownership and VM slot, expression and default-result masks
use one shared resource classification. Closures inherit bounds and defaults use the
callee's lexical owner. Fixed resource leaves and unconstrained parameters remain
conservative. Focused regressions cover these distinctions, genuine aliases and linear
retain growth. The isolated full gate has 1,466 passes; the combined gate has 1,475
passes, zero failures and three ignored tests.

The historical [600-second Min Stack run](../results/extended600-lc0155-2026-09-05.json)
timed out on both backends. The [full original-workload follow-up](../results/runtime-owner-lc0155-2026-09-05.json)
passes all five tests on both backends at the original 120-second process budget, using
the attested release compiler at `1c23e98` plus the recorded two-file CLI overlay.
Only the source verification header changed; declarations, assertions and inputs remain
byte-identical. The subsequent [72-file run](../results/runtime-owner-reviewed72-2026-09-05.json)
also passes. These runs establish full-file verification separately from the smaller
counter diagnostics; concurrent elapsed times establish no benchmark speedup. The
separate tree COW defect is [WZA-009](WZA-009-place-validation-cow-cost.md).

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **dissolved.** The repair commit `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4` is
an ancestor of base `0f3049a8c149f1836d155b65c61dc30cc08022ca`. This record names
ROADMAP rows G-028 and G-056 as owners; both remain open for their broader gates.

The [crucible run](../results/crucible-0f3049a.json) built the release binary from the
clean base (SHA-256 `d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`).
It passes the unchanged original Min Stack workload, `problems/lc0155_min_stack.wzi`,
at the 120-second process budget. Formatting and warning-free checking succeed, and all
five tests pass on each backend: VM 1.42 s, tree walker 3.49 s, exit 0 for all four
processes. That run's command was:

```sh
py -3.12 evals/leetcode/harness/run_suite.py --build --timeout 120 --output evals/leetcode/results/crucible-0f3049a.json
```

The quadratic retain counts came from the dev-profile `text_bench` counter driver. The
[counter rerun](../results/text-bench-0f3049a.md) builds that driver from clean `0f3049a`
(SHA-256 `ebcecc66ad541827b5ade62b527b804ea89604f26cb2ef038d0ffd91d40793d1`) and passes all
twelve retained workloads with the expected output; its
[raw record](../results/text-bench-0f3049a.json) keeps every command and counter. At 1,000,
2,000 and 4,000 push/pop pairs the tree walker records 86,016, 172,016 and 344,016 retains,
matching the repair evidence's `86N + 16`. The VM records 72,006, 144,006 and 288,006
retains, each `5N + 2` below the repair evidence's `77N + 8`. The concrete `List<Entry>`
controls now record the same counts as the generic workloads on both backends. Elapsed
times were measured under concurrent host load and are not a benchmark.

The [VM retain bisect](../results/vm-retain-bisect-0f3049a.md) of 2026-09-27 measures
`1c23e98` itself at `77N + 8`, reproducing the repair evidence, and finds the change in
`cc2b201c6d6c4d90e08ffb03e94fd35eade041af` ("Preserve argument snapshots and validate
borrowed owners"). Its parent `ce56921` records 77,008, 154,008 and 308,008 VM retains;
`cc2b201` records 72,006, 144,006 and 288,006. Across that commit only VM retains and
releases fall, by `5N + 2` each; allocations, clones and every tree-walker counter are
unchanged. This verdict therefore rests on both backends' linear retain counts, each
accounted for from the repair commit to `0f3049a`, together with the repair commit and
the full-workload pass.
