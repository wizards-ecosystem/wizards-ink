<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-015: Library gaps the 2026-10-22 programs still meet

- Severity: P3
- Kind: gap
- Area: prelude, spec
- Found by: the 54 comparison programs authored or refreshed on 2026-10-22
- Law: spec/03 lists the List helpers; ADR-0094 gates new surface on recorded evidence.
- Status of law: gap.
- Planned: G-056 (library and interface gaps).

## Evidence

Each gap below was met while writing a solution or its tests. The solutions use the
honest spelling the language has; none hides the gap.

| Gap | Programs that asked | Spelling used instead |
| --- | --- | --- |
| `any(f)` on List | LC73 solver, LC210 oracle test, LC211 test, LC212 test | `!xs.all(fn(x) { !p(x) })`, `xs.count(f) > 0`, chained `\|\|` |
| Descending ranges | LC10, LC115 solvers; LC238, LC42 earlier | `for k in 0..=n { let i = n - k }` |
| Compound bit assignment `&=`, `\|=` | LC191 solver | `rest = rest & (rest - 1)`; `no-bit-assignment` now names the refused spelling and teaches explicit assignment for a mutable name |
| `pow` | LC435 test | a running product |
| List `remove(i)` | LC312 reference test | `xs[0..i].concat(xs[i + 1..xs.len()])` |
| Open-ended slice `xs[i..]` | LC312 reference, LC2 drivers | `xs[i..xs.len()]` |
| `Set.to_list()` | LC212 test | a loop that pushes each element |

`any` is the only one asked for by a solver and by three tests. The owner approved
[ADR-0165](../../../docs/decisions/0165-list-any-stops-at-the-first-match.md) on 2026-10-23:
Copy elements, left-to-right visitation, false for an empty list, and return at the first
match, with ordinary callback effects and failures. The prelude implementation passes
the [focused runtime controls](../../../crates/wizc/tests/list_any.rs), including
suspension and cancellation on the VM and native-enabled runtime; the sequential tree
walker retains its explicit concurrency refusal. Integrated qualification and algorithm
comparisons remain open. This decision does not close G-056 or the other gaps in the table.

The direct uses in LC73, LC210 and LC211 now use `any`. LC212 keeps its four recursive
calls joined by `||`: expressing them as `any` would construct a four-element list and
add callback and helper frames at each recursive step. This is a source-level cost
argument, not a measured speed comparison.

## Suggested action

Finish qualifying `any` against ADR-0165 and verify the three changed uses. The `&=` and
`|=` diagnostic repair is implemented under G-055; neither operator is admitted. Its
acceptance tests use `faucet/bit_assignment-01.wzi` to require targeted refusal and
operand recovery in the parser, lowering, resilience and query suites. The other library
gaps stay open. Descending ranges remain the open Range decision recorded by the
library stream.
