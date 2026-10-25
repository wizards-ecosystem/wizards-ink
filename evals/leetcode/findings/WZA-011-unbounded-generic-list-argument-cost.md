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
- Status of law: repaired on the VM, the tree walker and the native tier with no API
  change (`slice` keeps its unbounded `T`), except on the two paths named below, which
  stay an open conflict with spec/03's O(1) slice law for the owner. The repair is
  `implemented` and `tested`; the probe and LC271 timings below are single runs on a
  shared host, not a qualification.
- Repair: when the program checks without errors, the checker plans each generic
  function's body, its parameter defaults and every closure it creates (task bodies
  included) a second time as if every type parameter had `Copy`, which is what
  monomorphizing a `Copy` instantiation would plan. A direct call or `try` conversion
  whose type arguments are all `Copy` under the caller's bounds runs that plan, so the
  list argument is shared and the slice is a window; the defaults it fills run the
  callee's plan, a closure value carries the plan of the frame that created it wherever
  it is called or spawned, and a call from inside such a plan qualifies the same way, so
  `slice` called from a generic relay stays O(1). The native tier resolves every call
  target through the same choice. Resource instantiations keep their structural cleanup
  on every exit. `wzi test --coverage` counts what runs in the `Copy` plan for the
  general body's sites and declares no sites for it.
- Still general (open conflict with spec/03): a call through an interface requirement
  runs the implementation its dictionary names, which the call site does not know, so it
  runs that implementation's general plan. A resource's `close` that cleanup calls also
  runs the general plan: the runtime holds only the value, not the type arguments of a
  generic resource, so it cannot tell whether they are `Copy`. A function whose Copy plan
  the checker declines runs the general plan for every instantiation: `Unplanned` when
  planning it for `Copy` reported a diagnostic or needed a temporary the general plan
  lacks, and `Unchecked` when it holds a node the checker rejected, which a running
  program never does. Every program that gets a plan records each requirement call and
  each declined function with its reason (`Checked::copy_declines`); a cleanup's `close`
  is not a call site and has no entry. Carrying the choice in dictionary values and in
  cleanup plans would close the first two. An unbounded generic function cannot be a
  function value (`effect-polymorphic-value`), and a closure over a `List<T>` of such a
  `T` cannot escape (`escaping-effectful-fn`), so neither path exists.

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
shared host, before the repair):

| Call | VM | Tree walker |
| --- | ---: | ---: |
| `cs.slice(i..(i + 1))` | 0.97 s | 1.04 s |
| `cs[i..(i + 1)]` | 0.05 s | 0.05 s |
| `unbounded(cs)` | 0.41 s | 0.41 s |
| `bounded(cs)` | 0.04 s | 0.05 s |

LC271's decoder takes one `cs.slice(...)` per record over a 250,000-character list; 1,000
records decode in 6.1 s and 2,000 in 29.2 s.

After the repair the four probe tests take 0.04 to 0.08 s each as whole `wzi test`
processes on either backend, and LC271's five tests pass in 0.25 s on the VM and 0.35 s on
the tree walker.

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

Carry a finalized, verified cleanup requirement with each generic instantiation through
calls, function values, closures, defaults, dictionaries and task entry. A requirement
that proves the actual element type is `Copy` can skip resource traversal and select an
O(1) slice window for either unique or shared backing. Resource-bearing instantiations
retain the typed owner and structural cleanup plan on every exit. Unresolved type
variables, recovery errors and physical sharing cannot supply that proof.

## Rejected sharing shortcut

Skipping cleanup when aggregate storage has more than one reference is unsound. The tree
walker can retain temporary aliases beside a typed cleanup owner: an early `return` in
`([[resource_value]], { return })` left the first operand in a pending continuation and
skipped its close under that shortcut. Pattern projections and destructured parameters
also have physical aliases, and a read parameter may borrow a resource-bearing aggregate.
Resource ownership therefore cannot be inferred from reference count alone.

The next repair must use actual type or cleanup facts, preserve structural resource
cleanup on every exit, and make a unique `Copy` slice construct a window as well as a
shared one. Window construction and destruction of abandoned backing storage have separate
costs; the latter still follows the bounded deferred-retirement mechanism.
