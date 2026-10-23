<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-011: A List argument to an unbounded generic parameter costs O(n) per call, so `xs.slice(r)` is not O(1)

- Severity: P1
- Kind: performance
- Area: VM, tree-walk, prelude
- Found by: `problems/lc0271_encode_and_decode_strings.wzi` (times out at 120 s on both
  backends, and the VM exits with `0xC0000409` after `memory allocation of 29360128 bytes
  failed`); `probes/perf_unbounded_generic_argument.wzi`
- Law: spec/03: "A slice is a value that shares the underlying buffer, so taking a slice
  is O(1) (a reference-count bump)". "Pure reads also have the UFCS spelling
  `xs.slice(range)`."
- Status of law: defect for `slice`; the generic cost itself is a documented conservative
  choice (WZA-008 repair: "Fixed resource leaves and unconstrained parameters remain
  conservative").
- Planned: none known.

## Repro

```wzi
fn unbounded<T>(xs: List<T>) -> Int {
    xs.len()
}

fn bounded<T: Copy>(xs: List<T>) -> Int {
    xs.len()
}
```

Calling each 5,000 times on one 5,000-element `List<String>` (probe file, release build,
shared host):

| Call | VM | Tree walker |
| --- | ---: | ---: |
| `cs.slice(i..(i + 1))` | 0.97 s | 1.04 s |
| `cs[i..(i + 1)]` | 0.05 s | 0.05 s |
| `unbounded(cs)` | 0.41 s | 0.41 s |
| `bounded(cs)` | 0.04 s | 0.05 s |

LC271's decoder takes one `cs.slice(...)` per record over a 250,000-character list; 1,000
records decode in 6.1 s and 2,000 in 29.2 s.

## Expected

Taking a slice through `slice` costs what `xs[range]` costs: O(1).

## Actual

`slice` is prelude Wizzy, `pub fn slice<T>(xs: List<T>, window: Range) -> List<T>`, with
no bound on `T`. For an unconstrained parameter the runtime treats the list as possibly
resource-bearing, and the argument's cleanup visits every element on each call. A
`T: Copy` bound removes the cost, as WZA-008's repair intended.

## Impact on the suite

LC271 (outside the qualified set because its statement is premium-only) fails current
verification. Authors were told to write `xs[a..b]`; any reader following spec/03's UFCS
spelling meets quadratic time. Other unbounded prelude functions (`map`, `concat`) are
already O(n), so only their constant changes.

## Suggested action

Either make an argument's cleanup proportional to the references it actually releases
(a retained, still-shared list needs no element scan), or give `slice` an implementation
whose cost does not depend on `T`'s bounds. The first also fixes user generics.
