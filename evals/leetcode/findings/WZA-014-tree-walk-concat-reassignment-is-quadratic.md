<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-014: `out = out.concat(part)` is linear on the VM and quadratic on the tree walker

- Severity: P2
- Kind: performance
- Area: tree-walk
- Found by: an LC25 test helper (first tree-walk run took 3 min 14 s);
  `probes/perf_call_and_concat_costs.wzi`
- Law: spec/02 value semantics with copy-on-write; the two backends are specified to agree
  on results, not on cost.
- Status of law: gap.
- Planned: none known.

## Repro

```wzi
fn concatenated(n: Int) -> Int {
    var out = List<Int>()
    for i in 0..n {
        out = out.concat([i])
    }
    out.len()
}
```

Release build, shared host: 10,000 appends take 0.04 s on the VM and 0.50 s on the tree
walker; 20,000 take 0.06 s and 1.86 s.

## Expected

`concat` consumes a uniquely held left operand and extends it in place
(`WzList::concat`), so reassigning the result is amortized O(len(part)) on both backends.

## Actual

The tree walker still holds `out` while the call evaluates, so the left operand is shared
and every append copies it. The VM transfers the last use and does not.

## Impact on the suite

Test helpers only; no qualified solver uses the pattern. The LC25 helper was rewritten with
`push`.

## Suggested action

Give the tree walker the VM's last-use transfer for a call argument that is the same
variable the statement assigns.
