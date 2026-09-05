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
