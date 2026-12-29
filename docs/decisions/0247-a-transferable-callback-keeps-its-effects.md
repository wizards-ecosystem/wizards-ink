# ADR-0247: A transferable callback keeps its effects

- Status: accepted
- Date: 2026-12-28
- Extends: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md), [ADR-0211](0211-a-function-type-with-no-uses-holds-no-capability.md)

## Problem

`std.http.serve` starts one task per connection, but its callback is fixed to `uses ()`.
Changing that to an ordinary effect-polymorphic parameter does not work: the callback
may hold a capability, and `[S-SPAWN]` correctly refuses to carry an unknown function
value into a task. A real service must read files and call other services without
serializing requests or handing a capability to a task invisibly.

## Program

[`http_service.wzi`](../../examples/v0.3/http_service.wzi) is the service program.
Its handler serves a file and makes a loopback HTTP request. The boundary reads:

```wzi no-parse
pub fn serve(
    root: Caps,
    listener: net.Listener,
    handler: transfer fn(Request, Caps) -> Response,
) uses net.listen {
    // Each accepted connection moves its socket and receives delegate(root).
}
```

The handler receives its root in the worker and narrows it there. Its environment
may contain ordinary transferable data, such as the preview session, but no bare
capability. Its `fs.read` and `net.connect` calls enter the caller's inferred row.

## Decision

`transfer fn(A) -> B` is a by-value callback parameter contract. It has the same
capture-polymorphic effect row as an ordinary top-level by-value `fn` parameter,
but its argument must be safe to copy into a task. A closure literal qualifies
when each of its captures is both `Copy` and `Transfer`, or is another callback already
proved by this contract. An immutable alias to such a closure also qualifies.
A named function with no environment qualifies. An unknown function
value does not qualify. The proof travels through a declared parameter to its
body, where `spawn` may capture that parameter; it does not change the callback's
effect row or grant authority. A transferable callback has no default: each call
supplies a value to prove. A declaration with such a parameter cannot be
erased to an ordinary first-class function type, which has no place for the
contract. The checker refuses that conversion rather than dropping the proof.
`std.http.serve` delegates the explicit first `Caps` argument once per accepted connection
and invokes the callback in that connection's task. The existing two-argument
authority-free `serve` remains available.

## Rejected

- Remove `uses ()` and pass the callback through `spawn`: it permits a capability
  hidden in an unknown closure and violates ADR-0184.
- Handle effectful callbacks on the accept task: one slow request blocks other
  handlers and abandons the one-task-per-connection service contract.
- Make every `fn` implement `Transfer`, or wrap every `Copy` value in `Delegated`:
  a function can hold a capability or channel, and a channel is `Copy` but cannot
  cross a task boundary.
- Give `serve` a fixed union of possible handler effects: every caller would need
  authority its handler never exercises.

## Interactions

- **Memory:** a proved callback is copied into a connection task as other copied
  captures are; no new object representation is required.
- **Effects:** a top-level transferable callback forwards its actual argument row.
- **Authority:** capability values enter workers only through explicit `delegate`.
- **Concurrency:** each connection retains its own task and supervised handler.
- **Tooling:** parsing, formatting, hover, interface diff and diagnostics preserve
  or display the parameter contract; first-class erasure is an error.
- **Native and component boundaries:** foreign callback declarations reject this
  task contract; their binding clauses govern that boundary. The VM and native
  worker paths enforce the same call.
- **Self-hosting:** the Wizzy compiler parses and checks the same contract as stage 0.

## Migration status

The new parameter contract lands before a stable preview under ADR-0126. Existing
two-argument `serve` calls keep their meaning. A pinned project that uses the new
overload needs the compiler revision that understands `transfer fn`.

## Acceptance

The service example checks and runs under both engines with `fs.read` and
`net.connect` in its caller row, including concurrent loopback requests. A
closure that captures `Caps` or `Channel` is refused at the `transfer fn`
argument, as is an unknown function value, in
[`a_transfer_callback_rejects_hidden_captures.wzi`](../../crates/wizc/tests/programs/capabilities/a_transfer_callback_rejects_hidden_captures.wzi).
Calling through a first-class value
cannot erase that refusal. The standard HTTP corpus still passes.

## Rationale

The qualifier marks the one fact that the existing type and row do not express:
whether the value can cross into another task. Its transfer proof stays separate
from the effects the value may exercise, so a library callback can be effectful
without becoming an implicit authority handover. The accepted service requires
this distinction and removes its artificial empty row.

## Revisit if

Function types gain a compositional transfer qualifier with the same proof, so
declared functions using this parameter can become first-class without erasure.
