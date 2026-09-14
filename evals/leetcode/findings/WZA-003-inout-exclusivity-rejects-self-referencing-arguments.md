<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-003: `xs.swap(i, xs.len() - 1)` and `xs.push(xs.len())` are rejected by inout exclusivity

- Severity: P2
- Kind: limitation
- Area: checker
- Found by: scratch probe while writing `AUTHORING.md`; recurs in swap-based partitioning, heap-sift, and index-stack idioms
- Law: spec/05 "Exclusivity. Nothing else in the same call may touch a place passed `inout`: `f(&n, n)` is `exclusivity`". `wzi explain exclusivity` shows `take(&xs, xs.len())` as the canonical example.
- Status of law: limitation
- Planned: yes. ADR-0136 item 1, "Two-phase `inout` calls ... `xs.push(xs.len())` and `counts.push(counts[index])` compile", scheduled for M1.

## Repro

```wzi
fn swap_ends(xs: List<Int>) -> List<Int> {
    var ys = xs
    ys.swap(0, ys.len() - 1)
    ys
}
```

```text
error[exclusivity]: `ys` is passed inout in this call, so it cannot also be read here
58 |     ys.swap(0, ys.len() - 1)
```

## Expected

As specified today. After ADR-0136 lands, the call compiles because ordinary arguments
are evaluated before the exclusive access begins.

## Actual

Rejected; the fix is `let last = ys.len() - 1` on the line before.

## Impact on the suite

Low per occurrence, high in frequency: the receiver's own length or an element of the
receiver is the most common second argument to `swap`, `push`, and index-based sifts in
array problems. Every occurrence costs a binding line and a name. The diagnostic is
clear and names the repair.

## Suggested action

None beyond confirming the M1 row. The audit records how often it bit (see the manifest
friction counts) as evidence for the ADR-0136 program.

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **reproduced.** ROADMAP row G-040 (two-phase `inout` evaluation, ADR-0136 item 1)
is open, and spec/05 still states that the check "currently begins during argument
evaluation, so `xs.push(xs.len())` is refused". The status of law is unchanged: limitation.

The command ran from the repository root at clean base `0f3049a8c149f1836d155b65c61dc30cc08022ca`,
using the release binary built by the [crucible run](../results/crucible-0f3049a.json)
(`target/release/wzi.exe`, SHA-256
`d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`), written `wzi` below.

```sh
wzi check evals/leetcode/probes/diag_inout_self_read.wzi
```

```text
error[exclusivity]: `ys` is passed inout in this call, so it cannot also be read here
 --> evals/leetcode/probes/diag_inout_self_read.wzi:5:5
5 |     ys.swap(0, ys.len() - 1)
  |     ^^^^^^^^^^^^^^^^^^^^^^^^
```

Exit code 1. This is the one diagnostic recorded above, now with its span.
