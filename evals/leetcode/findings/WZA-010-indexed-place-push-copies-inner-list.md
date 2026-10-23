<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-010: A push through an indexed or keyed place copies the inner collection every time

- Severity: P1
- Kind: performance
- Area: VM, tree-walk
- Found by: `problems/lc0210_course_schedule_ii.wzi` (adjacency lists at the original
  maximum density); `probes/perf_nested_place_push.wzi`
- Law: spec/03: "A present entry is also a place, so `m[k].push(v)` updates it in place";
  spec/02: the compiler "copies-on-write any shared link in the chain exactly once".
  `wzi explain-memory` on the probe reports `lists[0]  moved out and put back around
  push, 1 hop uniquified`.
- Status of law: defect. The place is unique, yet every call copies it.
- Planned: none known. The conservative scope was chosen in `574d9204` ("Strengthen Copy
  seating only for direct constant-field local places").

## Repro

```wzi
fn nested(n: Int) -> Int {
    var lists = List<List<Int>>()
    lists.push(List<Int>())
    for i in 0..n {
        lists[0].push(i)
    }
    lists[0].len()
}
```

`crates/wizc/examples/text_bench.rs` on a `main` that runs this loop 4,000 times reports
`cow_clones: 4000` and `retains: 4001` on the VM: one full copy of the inner list per push.
On the probe file (release build, host shared with other runs):

| Place | 20,000 pushes, VM | Tree walker |
| --- | ---: | ---: |
| `lists[0].push(i)` | 1.34 s | 1.84 s |
| `groups[0].push(i)` (map entry) | 0.88 s | 1.72 s |
| `bag.items.push(i)` (struct field) | 0.05 s | 0.07 s |

Doubling the count to 40,000 multiplies the indexed time by about five, so the cost is
quadratic in the inner length.

## Expected

The inner list is held only by the outer one, so the push is amortized O(1), as the field
case already is.

## Actual

A non-linear `inout` argument is seated in `Copy` mode. The VM's memory pass
(`strengthen_inout_seating` in `crates/wizc/src/vm/memory.rs`) and the tree walker
(`can_move_copy_inout` in `crates/wizc/src/interp/eval.rs`) promote it to a move only when
every projection is a field. An `Index` or `Key` projection keeps the copy: the place is
read (one retain), the callee's mutation detaches it (one clone of the whole inner list),
and the writeback replaces the original.

## Impact on the suite

Every adjacency list, bucket or grouped map built with `xs[i].push(v)` or the documented
grouped update `m.insert_if_absent(k, []); m[k].push(v)` pays O(inner length) per push.
LC207, LC210, LC743, LC347, LC49 and LC127 use it. Their original maxima stay inside the
120-second budget except LC210's complete 2,000-course DAG (1,999,000 prerequisites), which
the problem file records as uncovered.

## Suggested action

Decide whether `Index` and `Key` projections may be seated by move under the same
conditions as field paths (local, non-cell, not borrowed, no cleanup observer). The
existing move path (`take_projected`, validated by `CheckPlace`) already handles both
projections for linear values, and `for inout` already leaves an element hole under the
rules spec/04 states. The memory-engine owner should confirm the failure-content rule from
`574d9204` before widening it.
