# Linear channel endpoints

A design proposal, researched but not decided. It would supersede the identity-dataflow
half of the deterministic-scope checker with a type-level guarantee; the decision belongs
to a future ADR.

## The claim

Deterministic scopes need "one sending task per channel". Today the checker proves it by
dataflow: tracking channel identities through locals, aggregates, helpers, and call
contexts (~1,700 lines in `check/determinism.rs`), with [ADR-0088]'s conservative rules
patching the shapes dataflow cannot see (aliased arguments, loop spawns over premade
channels).

The literature answer is older and stronger: make the send capability itself a **linear
value**. Kobayashi, Pierce and Turner's *Linearity and the Pi-Calculus* (1996) types
one-owner channels directly; session types (Honda; Gay and Hole; Yoshida) build entire
protocols on linear endpoints; industry converged the same way — Rust's `oneshot::Sender`
is move-only, Pony's reference capabilities make races unrepresentable, and everything
cloneable (Go channels, `mpsc::Sender`) gives the guarantee up.

Wizzy already owns the enforcement machinery: structural linearity (ADR-0082) tracks
moves, joins branch states, and rejects double use with good diagnostics. If the sending
half of a channel were a linear value, both ADR-0088 holes become ordinary move errors *by
construction*:

```wzi no-parse
let (send, recv) = channel(0)
scope deterministic {
    let t = spawn worker(send)   // moves the capability
    send.send(1)                 // use-after-move — already an error today
}
```

```wzi no-parse
for i in [1, 2] {
    spawn send.send(i)           // moved on the first turn; the loop pass
}                                // already rejects a move-in-loop
```

A list of senders is a list of linear values, so element distinctness — the fact the
identity analysis cannot prove — is free: moving each element out is the proof.

## What it would change

- `channel(n)` yields an endpoint pair (or a channel plus a linear sender view; surface
  to be designed against real programs, per CONTRIBUTING's programs-first rule).
- Send/close move through the sender endpoint; receive through the receiver. Multi-owner
  channels outside deterministic scopes need a deliberate story (a clonable sender is
  exactly the capability that forfeits the deterministic guarantee — plausibly a distinct
  type, so the scope check becomes "no clonable sender crosses this boundary").
- Most of the identity lattice in `check/determinism.rs` retires; scope facts keep only
  driver-crossing ownership and cleanup analysis.
- Spec 11's channel section, every concurrency example, and the fixtures migrate.

## What must be answered before an ADR

1. Surface: destructuring pair vs. method-derived views, and what `Channel<T>` means in a
   type position afterwards.
2. The non-deterministic default: whether plain scopes keep today's unrestricted channel,
   and whether that splits the type or only the mode.
3. Receive side: single-consumer as linear too (symmetric), or shared.
4. Migration cost across `examples/`, the prelude, and the corpus — measured by porting
   them, not estimated.
