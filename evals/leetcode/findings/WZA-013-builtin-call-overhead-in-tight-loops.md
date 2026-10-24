<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-013: A builtin call such as `max(a, b)` costs several times the comparison it replaces

- Severity: P2
- Kind: performance
- Area: VM, tree-walk
- Found by: `problems/lc0312_burst_balloons.wzi` (its n = 300 maximum spends most of its
  time in `most = max(most, coins)`); `probes/perf_call_and_concat_costs.wzi`
- Law: spec/03 lists `max(Int, Int) -> Int` as a primitive; no cost is specified.
- Status of law: gap.
- Planned: unresolved runtime cost; G-029 owns cost invariants and G-098 owns measured
  cost attribution. G-028 measures compiler scalability, not guest execution cost.

## Repro

`probes/perf_call_and_concat_costs.wzi`, 3,000,000 steps each, release build, shared host:

| Loop body | VM | Tree walker |
| --- | ---: | ---: |
| `best = max(best, i % 1000)` | 1.86 s | 3.77 s |
| `if value > best { best = value }` | 0.53 s | 3.08 s |

On LC312's maximum the author measured 32.8 s with `max` against 4.8 s with the
comparison on the VM.

## Expected

No law; a primitive the language recommends for this job should cost about what the
comparison costs.

## Actual

Each builtin call goes through the general call path (argument window, dispatch, result
delivery), about 0.4 microseconds per call on the VM here.

## Impact on the suite

LC312's problem file takes about 44 s on the VM and 75 s on the tree walker. The solvers
keep the idiomatic `max`; the cost is recorded, not written around.

## Suggested action

Lower small pure scalar builtins (`min`, `max`, `abs`) to direct instructions on both
backends, or measure where the call path's time goes first.
