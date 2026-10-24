# Resources and uniqueness

A `resource` is a type whose values have exactly one owner, such as a file handle or a
transaction: passing one moves it, and every exit runs its cleanup once.

Using a resource after the move is a compile error. Separately, the compiler proves
ordinary values unique so it can update them in place. This page draws the line between
the two: the first is a contract that can reject a program, and the second is an
optimization that never can.

Decision: [ADR-0015 §resources](../decisions/0015-object-model.md), refined by
[ADR-0025](../decisions/0025-resource-cleanup.md) and structurally completed by
[ADR-0082](../decisions/0082-linearity-is-structural.md). Structural aggregates, `Copy`,
partial moves, consuming iteration, and the unified unwind machine are held. The normative
surface is [spec/12](../spec/12-resources.md).
[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) adds typed
resource-limit propagation through that same unwind. Implicit close admission is exempt,
explicit close and ordinary helpers stay budgeted, and there is no fresh cleanup allowance.
Transferred arguments of a refused call remain owned for reverse cleanup with no body or
inout copy-out. The [runtime record](../research/guest-depth-runtime-2026-09-05.md) is the
implementation evidence for these boundaries, including nested failure projection, and
[STATUS.md](../../STATUS.md) states what holds today.

Wizzy has two systems that reason about uniqueness. The original draft brief never said
where one ends and the other begins; that boundary is the entire content of this design:

> **`resource` is a semantic contract. Uniqueness inference is an invisible
> optimization. The first may produce compile errors; the second never may.**

## `resource` types: the contract

Some values *are* inherently unique in the world: a file handle, a socket, a database
transaction, a lock, a GPU buffer, a non-duplicable capability. Declaring a type
`resource` makes linearity part of its **public API**:

```wzi
resource FileHandle {
    // fields...
}

fn process(input: FileHandle) { ... }     // takes ownership

let f = try open("data.txt")
process(f)                 // ownership moves into process
f.read_line()              // COMPILE ERROR: f was moved
                           //   note: moved into `process` on the previous line
```

Guarantees:

- **Non-copyable**: assignment and argument passing *move*; use-after-move is a compile
  error with a note pointing at the move.
- **Structural linearity**: tuples, ordinary structs, enums, and collections are linear
  exactly when one of their reachable components is linear. Extraction from those
  aggregates moves ownership by place; no wrapper or prelude type is privileged. A
  declared resource is the leaf itself, so only a consuming pattern may decompose it.
- **Deterministic cleanup**: normal scope end, `return`, failing `try`, `break`,
  `continue`, panic, cancellation, and process termination use the same explicit unwind
  state machine. It closes expression intermediates and bindings in one reverse
  ownership-acquisition order, then recursively closes aggregate components in their
  specified reverse order.
- **Shielded, complete unwind**: cleanup may suspend or fail. Cancellation remains
  shielded until cleanup finishes; later failures and termination requests are suppressed
  under the first cause without skipping remaining cleanup.
- `inout` borrowing of a resource is allowed (`fn read_line(f: inout FileHandle)`); use
  without consuming, exclusivity enforced like any `inout`.
- `read` borrowing leaves a resource with its owner (`fn size(f: read FileHandle) -> Int`):
  the callee may read it but never move or clean it, and the place stays borrowed until the
  call returns. Prelude queries such as `len` take their receiver `read`, so a query never
  closes anything ([spec/05](../spec/05-functions.md#read-parameters)). It lowers to the
  WIR-M `borrow` operand, which the validator checks against the callee's `read`
  declaration.
- **Crossing tasks by move**: a resource whose fields are `Data` or themselves
  transferable has `Transfer` and may be sent on a channel, captured by `spawn`, or
  returned from a task; the move leaves exactly one owner at every instant, and a value
  left in a dropped channel or an unjoined result is closed when its owner retires
  ([ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md),
  [spec/11](../spec/11-concurrency.md#crossing-between-tasks)). A resource holding a
  function or a task or channel handle stays on its task.

The keyword is deliberately *rare*: ordinary data (structs, lists, strings) never needs
ownership reasoning. If a type doesn't represent something the outside world holds
uniquely, it isn't a `resource`.

Every nominal resource type needs exactly one `fn close(r: T)` in its own module, and that is
the linear leaf operation. Aggregates derive cleanup from their components and need no
hand-written close. `Copy` names the generic ability to duplicate a value; resources and
their containing aggregates do not have it, while `Data` remains the stronger identity-
payload property and implies `Copy` and `Transfer`.

The compiler tracks live linear leaves through aggregates, branches, partial moves,
reassembly, and partially evaluated expressions. Every linear expression result has a
typed owner until its parent or destination takes it; successful transfer clears the
source owner. The compiler emits those structural cleanup plans statically. The runtimes
use the same re-entrant unwind for normal scope end, named exits, panic, cancellation,
and process termination; cleanup failure is suppressed without skipping later leaves.

## Uniqueness inference: the optimization

Separately, the compiler's borrow/uniqueness analysis
([memory.md](memory.md)) proves ordinary values uniquely referenced to reuse their
storage and skip copies. Rules of engagement:

- It never changes observable behavior.
- It never produces an error or warning.
- It never leaks into signatures, docs, or diagnostics, except through *opt-in*
  transparency: `wzi explain-memory` shows its decisions
  ("`buffer` reused in place; `user` stack-allocated; no counting on this path").

A programmer can write Wizzy for years without knowing this layer exists. That asymmetry
(contract visible, optimization invisible) is the design.
