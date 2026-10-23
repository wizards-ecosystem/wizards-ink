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
- Status of law: repair implemented and focused controls pass. Original-density runtime
  qualification remains pending; full commit-tier status belongs to the retained candidate
  check manifest. The original unique-place behavior copied the inner collection on every call.
- Repair: indexed and keyed local places use the same move seating as field paths when
  the root is direct, is not borrowed, and has no cleanup observer. Slices remain excluded.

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

The discovery run of `crates/wizc/examples/text_bench.rs` on a `main` that ran this loop
4,000 times reported
`cow_clones: 4000` and `retains: 4001` on the VM: one full copy of the inner list per push.
On the probe file (release build, host shared with other runs):

| Place | 20,000 pushes, VM | Tree walker |
| --- | ---: | ---: |
| `lists[0].push(i)` | 1.34 s | 1.84 s |
| `groups[0].push(i)` (map entry) | 0.88 s | 1.72 s |
| `bag.items.push(i)` (struct field) | 0.05 s | 0.07 s |

In that run, doubling the count to 40,000 multiplied the indexed time by about five,
consistent with quadratic cost in the inner length.

## Expected

The inner list is held only by the outer one, so the push is amortized O(1), as the field
case already is.

## Original behavior

Before the repair, a non-linear `inout` argument was seated in `Copy` mode. The VM's memory pass
(`strengthen_inout_seating` in `crates/wizc/src/vm/memory.rs`) and the tree walker
(`can_move_copy_inout` in `crates/wizc/src/interp/eval.rs`) promoted it to a move only when
every projection was a field. An `Index` or `Key` projection kept the copy: reading the
place retained it, the callee's mutation cloned the whole inner list, and the writeback
replaced the original.

## Impact on the suite

The original behavior charged O(inner length) per push for adjacency lists, buckets and
grouped maps built with `xs[i].push(v)` or the documented grouped update
`m.insert_if_absent(k, []); m[k].push(v)`.
LC207, LC210, LC743, LC347, LC49 and LC127 use it. The discovery runs stayed inside the
120-second budget except LC210's complete 2,000-course DAG (1,999,000 prerequisites), which
the problem file records as uncovered.

## Repair and qualification

`strengthen_inout_seating` and `can_move_copy_inout` now accept field, index and key
projections under the existing root and cleanup-observer restrictions. The checked place
is taken before the call and written back after success. Panic and cancellation retain
the callee's existing ownership and cleanup path; shared links still detach before a
write so snapshots keep their values.

The regression cases in `crates/wizc/tests/memory/ownership.rs` measure unique indexed and
keyed pushes, check shared outer and inner snapshots, and exercise panic, cancellation and
refused call entry with exact cleanup output and balanced allocation counters. The five
controls passed on the 2026-10-23 repair candidate, together with compiler checking and
six focused Copy `inout` unit controls. Tree-walker, VM and native runs agree where
supported; task cancellation uses the VM and native tier. Every native case requires an
observed native region or closure start; fallback remains permitted. Unique indexed and
keyed cases record zero COW clones, while real aliases detach and preserve their values.
The original-density LC210 rerun remains pending. Full commit-tier qualification requires
a passing check manifest bound to the candidate; the focused results above do not establish
that pass. The existing cross-language graph population does not contain the dense 2,000-course
cases, so passing that population alone cannot close this finding.
