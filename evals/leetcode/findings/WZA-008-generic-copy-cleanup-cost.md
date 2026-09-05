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
