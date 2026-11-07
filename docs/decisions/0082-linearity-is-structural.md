# ADR-0082: Linearity and Cleanup Are Structural

- Status: accepted
- Extended by: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (resource-limit propagation through the same unwind; implicit close admission and helper accounting)
- Extended by: [ADR-0145](0145-wir-m-states-every-move.md) (the VM's unwind plans become program data)
- Amended by: [ADR-0168](0168-a-value-whose-linear-parts-moved-may-be-replaced.md) (an assignment reassembles a value whose linear parts all moved)
- Date: 2026-08-27
- Supersedes: [ADR-0025](0025-resource-cleanup.md)'s natural-end rejection,
  container prohibition, `Option`/`Result` exceptions, and named-exit-only cleanup
- Amends: [ADR-0012](0012-generics-in-v01.md),
  [ADR-0015](0015-object-model.md),
  [ADR-0024](0024-derived-traits.md), and
  [ADR-0071](0071-identity-payloads-require-data.md)
- Superseded in part by: [ADR-0179](0179-a-function-type-parameter-is-copyable-unless-marked-resource.md) (the generic clauses: a function's `<T>` is copyable and `<resource T>` opts in, and `Copy` is no longer written as a bound)
- Superseded in part by: [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (the rule that a resource never crosses a task
  boundary: an eligible resource moves atomically)

## Problem

The shipped resource checker recognizes nominal `resource` declarations, then forbids
ordinary tuples, structs, enums, and collections from containing them while granting
compiler-only exceptions to `Option`, `Result`, `Some`, `Ok`, and `Err`. This contradicts
the claim that those types and constructors are ordinary generic language definitions.
It also prevents a general public API from returning two resources or storing a dynamic
number of resources for deterministic cleanup.

Generic functions assume an unbounded `T` can be copied, so they reject resource
arguments even when a body uses its value exactly once. Adding another recognized wrapper
would grow the exception list rather than repair the missing mode rule.

Cleanup is separately incomplete. Named non-local exits have compiler-inserted closes,
while panic, cancellation, and process exit need the same re-entrant unwind machinery and
currently have no law for a cleanup that suspends or fails.

## Decision

**A type is linear exactly when a value of it may contain a linear component. Cleanup is
the structural fold over that type.**

### Modes and `Copy`

A declared `resource` is a linear leaf. The following are linear when any reachable
component is linear:

- tuples, ordinary structs, and enum payloads;
- `Option`, `Result`, and every other user enum by the same rule;
- `List`, `Map`, and `Deque` contents. A resource cannot be a `Map` key or `Set` element
  because it does not satisfy `Hash` or `Copy`.

`Task`, `Channel`, and future identity-owned stores continue to require `Data` for their
payload. Because resources and resource-containing aggregates are not `Data`, ADR-0071's
identity boundary remains unchanged.

`Copy` joins the compiler-derived operation traits. A type has `Copy` exactly when values
of that type may be duplicated:

- scalar values, functions, task/channel handles, and transparent aggregates of `Copy`
  components have it;
- a resource, anything containing one, and an opaque `resource` do not; an ordinary
  opaque value remains copyable without exposing any other structural operation;
- a generic parameter has it only under `T: Copy`.

An unbounded type parameter may be moved, stored once, returned, or passed onward. An
operation that duplicates it requires `Copy`. This constraint is part of the signature,
not inferred as an invisible rejection at an instantiation. `Data` remains the stronger
“safe behind an identity” property and implies `Copy`; `Copy` does not imply `Data`.

### Moving aggregates

Using a linear value by value moves it. Pattern binding and matching decompose ownership
into the bound components. Reading a `Copy` field or element copies it; extracting a
linear component is a move and leaves that place unavailable until the whole value is
reassembled. The checker tracks partial moves by paths, using the same place model as
`inout` exclusivity.

A `for` over a `Copy` iterable leaves its input usable. A `for` over a linear iterable
consumes it and moves each element into the binder. Collection queries that would return a
linear element by copy are unavailable; consuming operations such as `pop`, `remove`, or
linear iteration transfer it instead. No second move syntax is added: the type determines
whether an ordinary value use copies or moves, exactly as it already does for a nominal
resource.

### Derived cleanup

Only a nominal `resource` declaration supplies a `close(resource)` leaf operation. An
aggregate needs no hand-written `close`; abandoning it recursively closes its live linear
parts in deterministic reverse order:

- tuple positions and struct fields: reverse declaration order;
- an enum: reverse payload order of the active variant;
- `List` and `Deque`: back to front;
- `Map`: reverse insertion order, value then key for each entry.

Moved paths are skipped. `Option` and `Result` are no longer named by the checker; their
active variant follows the enum rule. The implicit cleanup's authority and behavior facts
are the union of its leaf closes. A generic operation that may abandon `T` forwards `T`'s
cleanup capture variable in the same way a higher-order call forwards its callback.

### One unwind protocol

Normal scope end, `return`, failing `try`, `break`, `continue`, panic, cancellation, and
process termination all enter one explicit unwind state machine. It closes live bindings
in reverse lexical order and structural components as above.

- Cleanup may use authority and may suspend; its capture summary is part of the enclosing
  function's inferred facts.
- Cleanup is shielded from cancellation. Cancellation becomes observable again after the
  current cleanup finishes, and the unwind continues with the remaining bindings.
- The first panic or termination request is primary. A cleanup failure is attached as a
  suppressed failure and cleanup continues. If no failure was already active, the cleanup
  failure becomes primary.
- A cleanup that blocks participates in the ordinary all-blocked detector. Shielding does
  not invent progress or a timeout.
- An `exit` requested during cleanup cannot skip the remaining cleanup. A second exit is a
  suppressed termination request; the first request keeps control.

The VM and tree walker implement the same protocol as explicit machine state. Rust stack
unwinding and host destructors are not guest cleanup mechanisms.

## Rationale

Structural propagation is the rule programmers already infer from `Option<File>`: the
wrapper cannot make the file copyable or optional to close. Applying it to every product
and container removes compiler-known constructor and type exceptions while preserving the
one semantic `resource` contract.

`Copy` names the exact generic requirement the old implementation assumed without saying.
Using `Data` would reject ordinary function values and identity handles that are safe to
copy, while an invisible mode constraint would make signatures incomplete.

One unwind state machine is required by the “one mechanism per job” rule and by behavior:
a close operation cannot know whether its scope ended through a return, a sibling panic,
or process termination. Shielding plus suppressed failures preserves both the original
cause and deterministic cleanup without pretending cleanup cannot fail or suspend.

## Revisit if

A real aggregate needs affine “at most once” rather than linear “exactly once” ownership,
or partial moves make ordinary code materially unreadable. The replacement must preserve
deterministic cleanup and generic compositionality; restoring named wrapper exceptions is
not compatible evidence.
