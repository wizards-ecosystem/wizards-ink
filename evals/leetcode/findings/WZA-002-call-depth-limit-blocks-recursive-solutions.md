<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-002: The fixed 4,000-frame call-depth limit rules out recursive solutions on LeetCode-sized inputs

- Severity: P1
- Kind: limitation
- Area: VM, tree-walk, spec
- Found by: `probes/vm_depth_limit_plain.wzi`
- Law: spec/07: "A guest call stack deeper than 4,000 frames panics with `call depth limit reached`, on every backend, and no `checked_` form exists ... The limit is fixed, not a tuning knob."
- Status of law: limitation
- Planned: none found. ROADMAP G-020 (stack contract removal) concerns the compiler's own stack, not guest depth.

## Repro

```wzi
fn depth(n: Int) -> Int {
    if n == 0 { 0 } else { 1 + depth(n - 1) }
}

test "depth 4100 exceeds the limit" {
    assert depth(4100) == 4100
}
```

```text
test depth 4100 exceeds the limit ... FAILED
    panic: call depth limit reached
```

Both backends agree (exit 1). `depth(3990)` passes.

## Expected

Per the spec, exactly this. The finding is about what the decision costs, not that the
compiler disobeys it.

## Actual

As specified.

## Impact on the suite

LeetCode constraints routinely allow linked lists of 5 x 10^4 nodes, trees of 10^4 nodes
(a degenerate tree is a 10^4-deep recursion), grids of 300 x 300 for DFS flood fill
(9 x 10^4 deep in the worst case), and memoized DP with recursion depth 10^4. In every
one of these the natural recursive solution is the one every other mainstream language
accepts (Python's default is 1,000 but is raised by one call; Go, Rust, Java, and C# grow
or size the stack in megabytes). Each affected problem in this suite must be written with
an explicit stack, which is the less readable program, or must keep its test inputs under
about 3,000 deep, which hides the difference from the grader. Combined with WZA-001, on
the VM the failure is an abort rather than a panic.

## Suggested action

Decide whether 4,000 is a v0.1 placeholder or a permanent language contract. If
permanent, the spec should say why (deterministic resource bounds across backends is the
obvious rationale) and the standard library needs the iterative building blocks that
make the workaround idiomatic (an explicit-stack traversal helper, or a documented
pattern in the spec). If a placeholder, a per-launch limit (`wzi run --max-depth`) keeps
the determinism argument while letting a 10^5-node traversal run; either way the limit
should be part of the language's published constraints list so LeetCode-style users are
not surprised at runtime.
