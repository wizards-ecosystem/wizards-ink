# ADR-0164: A query reads its receiver

- Status: accepted; implementation is under M1 qualification
- Date: 2026-10-23
- Amends: [ADR-0003](0003-value-semantics-inout.md) in the set of parameter modes, and [spec 12](../spec/12-resources.md) in what does not move a resource
- Extends: [ADR-0145](0145-wir-m-states-every-move.md), whose `borrow` operand the new mode lowers to

## Problem

A by-value parameter takes a resource. Before this change, `rig.lights.len()` on a
`List<Handle>` gave the list to `len`, which closed every handle before returning its
count. The call reads like a query and behaves like a teardown. `inout` is the only
non-consuming parameter mode in the previous surface, but a query needs neither its
mutable-place requirement, its `&` call marker nor its writeback.

The owner chose a third, user-declarable parameter mode spelled `read`, with by value
remaining the default, on 2026-10-22 and 2026-10-23. This record fixes that contract.

## Program

The resource fixture `a_read_query_leaves_its_receiver_open-01.wzi` in
`crates/wizc/tests/fixtures/embedded/programs/resources/` queries a list, deque, map,
option and result containing resources, then consumes the queried values. Queries leave
the resources with their owner. The study snippet
`evals/predictability/snippets/s12_teardown.wzi` contrasts the non-consuming query with
a by-value `tally` helper, which still consumes its list even though its body only reads it.

## Decision

**A parameter may be declared `read`: its caller keeps ownership for the duration of the
call, and the callee may read it without consuming or writing it.** By value remains the
default. The call has no new marker: both an ordinary argument and a UFCS receiver may
be lent. For copyable values, `read` and by value have the same value semantics.

For a linear argument, a binding or field path through a binding is borrowed in place
from its evaluation until the call returns. A later argument cannot move that place;
an overlapping `inout` argument is also refused as `resource-borrow-conflict`. Other
linear expressions are evaluated into caller-owned temporaries and cleaned when the
call returns or fails. An omitted `read` argument evaluates its default into such a
temporary, and the call site carries that temporary's cleanup authority.

A `read` parameter has one plain-name binder (`read-pattern` otherwise). Moving a linear
read parameter, returning it, binding it by value, consuming it in a pattern or loop,
or passing it to a consuming or mutating parameter is refused. Reading copyable fields
and lending the value to another `read` parameter are allowed. The callee never cleans a
read argument on normal return, panic, cancellation or refused entry. An interface
requirement and its conformance must agree on the mode.

A Wizzy function with a `read` parameter cannot be stored as a function value:
`read-fn-value` explains that ordinary `fn(...) -> ...` types pass arguments by value.
A closure may call such a function directly; its own parameter remains by value and
consumes a linear argument. Existing overloaded and cleanup-polymorphic prelude queries
also require direct calls or wrappers: `len` is ambiguous as a value, and a predicate such
as `is_some` retains its `effect-polymorphic-value` refusal. No borrowed function type,
implicit callable adaptation or stored read view is introduced.

The prelude queries whose receiver may hold a resource read that receiver: `len` on
`List`, `Deque` and `Map`; `contains_key` and `keys` on `Map`; `is_some` and `is_none` on
`Option`; and `is_ok` and `is_err` on `Result`. Consuming operations remain by value.
`read` is contextual before a parameter type and remains an ordinary name elsewhere.

> **Citation note, 2026-10-31.** `read` is parameter syntax added after the syntax faucet
> closed, so this record is the exception
> [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) and G-055 require: a
> superseding owner decision with an accepted program. This note changes nothing this record
> decides.

## Rejected

- **Keep the move and warn.** It keeps resource teardown in ordinary direct queries after
  the owner has decided queries must leave resources with their owner.
- **Wait for the predictability study.** The study still measures the remaining language;
  it is unnecessary to establish the already-decided query ownership rule.
- **Make queries `inout`.** It requires mutable places and a call marker, refuses immutable
  bindings and temporaries, and supplies a writeback that queries do not need.
- **A prelude-only flag.** User-written queries need the same ownership contract.
- **Put read modes into function types in this change.** A stored borrowed-callable
  contract is a separate surface decision; named read functions are refused as values.

## Interactions

- **Memory:** linear places lower to existing WIR-M borrow operands. Linear temporaries
  and defaults retain an explicit caller owner; the callee receives no cleanup obligation.
  Copyable values keep their existing value semantics.
- **Effects and authority:** the callee does not acquire an argument's close effects merely
  by reading it; the caller still accounts for cleanup it owns, including read defaults.
- **Concurrency:** a linear read parameter cannot move into `spawn` or a send. A suspended
  call keeps its caller owner until the call completes or unwinds.
- **Tooling:** signatures, hover, formatting and generated inventory retain the mode;
  `read-param-moved`, `read-pattern` and `read-fn-value` explain rejected uses.
- **Native and component boundaries:** current native lowering uses WIR-M's existing
  borrowed ownership. Foreign binding contracts remain the work of ADR-0128 and G-077/G-078.
- **Self-hosting:** no baseline or self-hosting claim changes.

## Migration status

M1, before the compatibility baseline of ADR-0126. Direct resource queries no longer
consume their receiver; values close when their owner consumes or retires them. The
affected regression expectations and predictability key change together. There is no
compatibility epoch or migration command.

## Acceptance

Resource fixtures cover direct queries, user declarations, forwarding through an
interface, resource temporaries, default arguments, consumption refusals, overlapping
read/move or read/inout arguments, and matching interface modes. Success, panic, later
argument/default failure, depth refusal and cancellation keep exactly one cleanup owner.
A default's cleanup failure closes its remaining defaults and any undelivered linear
result. A call that omits a resource-bearing read default requires its cleanup authority.
Tree-walker and VM results agree on their common subset; native-tier tests retain backend
attribution, and the tree walker refuses task execution. The executable S12 key, spec
chapters 1, 2, 5 and 12, resource design, Core rules/index and generated reference agree.
The ordinary commit/merge and applicable unattended qualifications retain their actual
revision and scope; this record alone declares no roadmap row held.

## Rationale

Ownership belongs to the declaration's parameter mode. A direct query lends its argument,
while a by-value helper owns and eventually cleans its argument even when its body only
queries it. The same distinction applies to user code and prelude calls. Existing
function types keep their by-value contract; explicit closures make any consuming wrapper
visible, and unsupported named function values fail at the source boundary. There is no
second borrowing mechanism or inferred change to a caller's ownership.

The caller owns arguments that have no surrounding binding, including defaults. Retaining
that owner outside the callee makes normal return, refused entry, panic and cancellation
follow the same rule, and makes the call site account for the cleanup it actually performs.

## Revisit if

An accepted program needs a read result, stored borrowed view or function value with a
read mode. Such a program needs an explicit lifetime and ownership contract before the
surface is widened.
