# ADR-0130: A bug kills a fault domain and a supervisor reports it
- Amended by: [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) (the construct is built: `supervise [policy] { body }` returns `Result<T, Fault>`)

- Status: accepted
- Extended by: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (guest-depth FD-08 and child propagation; no supervision implementation)
- Date: 2026-09-04
- Extends: [ADR-0005](0005-colorless-concurrency.md),
  [ADR-0025](0025-resource-cleanup.md) and [ADR-0082](0082-linearity-is-structural.md)
  (one unwind protocol), [ADR-0083](0083-one-runtime-driver.md) (termination protocol),
  and [spec/07](../spec/07-errors.md) (panics are not catchable)

## Problem

[spec/07-errors.md](../spec/07-errors.md) draws the bright line at lines 9 to 13: bugs and
impossible states "panic", and panics "abort the program with a stack trace. They are
**not** catchable in v0.1 and are **not tracked as effects**". Everything built since keeps
that line. [spec/11-concurrency.md](../spec/11-concurrency.md) says a panicking task's
scope "records the failure", every sibling "is **cancelled**", and "the panic propagates
outward from the `scope` expression". [ADR-0082](0082-linearity-is-structural.md) runs
panic, cancellation, and termination through one shielded unwind, and
[ADR-0083](0083-one-runtime-driver.md) ends the story: "A panic with no exit request
produces code 1."

The line is right and the ending is wrong for one class of program. The godfile's owner
decision D07 ([godfile](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md), section 4) reads: "Add
explicit supervised fault domains; no general panic catching and no resuming a failed
stack." Constitution item 9 states the identity commitment behind it: "Expected failure
is data; bugs kill a fault domain. Recoverable failure uses `Result`. A panic never
resumes its failed stack. Ordinary panics propagate through structured scopes; an
explicit supervisor may contain and report a child fault." Today the only fault domain is
the process. A long-running service is a process, so one out-of-range index in one request
handler ends every other connection it was serving.
[docs/launch/readiness.md](../launch/readiness.md) already names this as a liability in
its "Correctness and security" checklist: a program that does arithmetic on untrusted
input "can be terminated by that input", which is "a denial-of-service property for any
service the `net` effect will later make possible".

The fork is between three languages. One lets ordinary code catch a panic, which turns
every bug into a value someone will handle badly and is the `throw`/`catch` system spec/07
refused. One keeps the process as the only fault domain, which the godfile's audit map
records as "Uncatchable panic kills server" (G-090, G-091). The third, decided here, adds
one construct that draws a smaller fault domain, lets the domain die exactly as a process
dies today, and reports the death to the code that drew the domain.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is the accepted
program: `http.serve` runs one green thread per connection and every handler is an
ordinary function. Under today's law a `greet` that indexes past the end of a query
string panics, the scope that owns the serve loop records the failure, every other
connection's task is cancelled, and the process exits with code 1. The program is correct
Wizzy and the outcome is the one the readiness record calls a liability.

[examples/v0.2/concurrency.wzi](../../examples/v0.2/concurrency.wzi) shows the machinery
this record builds on and does not change: `dashboard` leaves its scope "normally, by
`return`, or by a panic" only after every task it started has finished, and a failing
child is re-raised from the `scope` expression, which
[`crates/wizc/tests/concurrency.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/concurrency.rs)
(`a_failing_child_cancels_its_siblings_and_re_raises`) and
[`crates/wizc/tests/resources.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/resources.rs)
(`panic_cleanup_keeps_the_primary_and_suppresses_close_failures`) pin.

The shape this record reserves, sketched and not built:

```wzi no-parse
fn main(caps: Caps) uses io, net {
    let server = caps.net.listen(8080)
    http.serve(server, fn(req) {
        match supervise { route(req) } {
            Ok(response) => response
            Err(fault) => http.internal_error(fault.summary())
        }
    })
}
```

The handler's bug kills the supervised domain, `route(req)`'s private state is gone, and
the closure that drew the domain receives a value describing what died. No other
connection notices.

## Decision

**A panic kills the innermost fault domain that contains it, never less, and the only way
to draw a fault domain smaller than the process is one explicit supervised construct that
reports the death as a structured outcome.** The construct is spelled `supervise`; the
word is a landing site in the sense of [ADR-0122](0122-the-freeze-covers-what-compiles.md)
and is not lexed until the milestone that implements it, at which point its implementing
record moves it into the claimed column of [ADR-0056](0056-reserved-ledger.md)'s ledger.
Its body runs as a structured scope. A panic inside it terminates the body and everything
the body started, performs [ADR-0082](0082-linearity-is-structural.md)'s shielded cleanup
in the same order and under the same suppression rules as a process-level panic, discards
every value the body still owned, and returns to the supervising code a structured
outcome carrying the panic, the cancellation that followed it, and the cleanup chain with
its suppressed failures. The failed stack is never resumed and no value the body owned at
the moment of the panic is observable afterwards. The supervising code chooses one of four
policies: propagate the fault outward as a panic, convert it to a request failure as an
ordinary `Result`, restart the body from a clean entry point, or stop. Restart limits and
backoff are explicit library policy passed to the construct, never a default the runtime
invents. An external effect the body performed before it died is never silently replayed:
a restart re-enters the entry point and nothing else. Ordinary code still cannot catch a
panic: outside a `supervise` the rules of spec/07 and spec/11 hold unchanged, and inside
one the panic is still not caught, since the code that observes it is the code that drew
the domain, not the code that failed. The meaning of every failure kind, including which
domain dies, what cleanup runs, what payload is reported, whether replay is permitted, and
who may catch, convert, or restart, is fixed by the unified failure-domain table in
[docs/design/interactions.md](../design/interactions.md#unified-failure-domain-table),
whose sixteen rows are `Result`, panic, child panic, cancellation, termination, deadlock,
OOM, execution-budget exhaustion, cleanup failure, host I/O error, capability denial,
component trap, native crash, malformed package, build-plugin failure, and scheduler
failure. That table is normative; a subsystem that needs a meaning of failure the table
does not give adds a row by record rather than inventing one.

## Rejected

- **General panic catching**, a `catch` or `recover` any function may write around any
  expression. Its kill reason is that the failed stack is what gets resumed: the code
  that catches is a frame of the same computation that failed, so every invariant that
  computation held at the moment of the bug is now the catcher's problem, and spec/07's
  finding that a `throw`/`panics` annotation system "would end up on nearly every function
  and prove nothing" applies to the catch side as it did to the throw side. A supervisor
  is not a catcher: it drew the domain from outside and receives nothing the domain owned.
- **Untyped links or a bare `Result` of the panic**, where a spawned task's `join()`
  returns `Err(panic)` and nothing more. Its kill reason is that it reports the first
  symptom and loses the chain: the cancellation that followed, the cleanup that ran, and
  the suppressed failures cleanup produced, which are exactly what an operator needs to
  read a crash. It also has no place for a policy, so restart and backoff would grow back
  as ad hoc loops around `join()`, one per service, which is the "one awkward spelling per
  implementation primitive" the constitution's item 14 refuses.
- **Making the process the only fault domain forever**, with resilience delegated to an
  external process manager. Its kill reason is the program above: `http.serve` runs
  connections as green threads in one process by design
  ([ADR-0005](0005-colorless-concurrency.md)), and a manager outside the process cannot
  restart one connection.

## Interactions

- **Memory.** A killed domain's private state is reclaimed by the ordinary unwind; nothing
  it owned survives. A value the body had already handed off, through a channel send that
  completed, a `join()` that returned, or a transfer under
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md), belongs to its
  receiver and is unaffected. G-092's handoff atomicity is what makes "discards private
  state" a clean cut rather than a leak or a double close.
- **Effects.** The body's inferred facts join the supervising function's exactly as a
  `scope` body's do. `supervise` is not an effect, and a panic remains untracked as an
  effect under spec/07; the construct changes where a panic stops, not what the compiler
  reports about it.
- **Authority.** A restart re-enters the entry point with the capabilities that entry
  point received; nothing is minted and nothing widens
  ([ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)). A capability
  denial is a request failure row in the table, not a panic, and a supervisor never
  converts one into the other.
- **Concurrency.** A supervised domain is a scope: first child failure is primary, siblings
  are cancelled, the domain reaches quiescence, then the outcome is reported. A nested
  supervisor reports to the one outside it under its own policy, so propagation is the
  ordinary scope re-raise and stop is a completed scope. The determinism contract of
  [ADR-0083](0083-one-runtime-driver.md) covers non-panicking executions, and a supervisor
  does not extend it: an outcome that reports a panic is outside the contract exactly as
  the panic was.
- **Tooling.** The outcome renders as the stack trace does today, one story through the
  spawn site, and is the payload the G-097 supervisor and cancellation-ancestry dumps
  read. `wzi explain` names the domain a panic killed.
- **Native and component boundaries.** A component trap is a child fault at the component
  boundary and is supervisable ([ADR-0128](0128-there-are-two-foreign-boundaries.md)). A
  native crash is not: the table's row says the process dies, and no `supervise` changes
  that, because trusted native code has no domain smaller than the process.
- **Self-hosting.** The compiler and first-party tools need no supervisor; the bootstrap
  subset ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)) excludes
  the construct, and the service loops `wzi serve`, `lsp`, and `mcp` gain it only when the
  G-028 per-request model does.

## Migration status

The construct lands at M2 or M6 under
[ADR-0126](0126-stability-is-earned-in-stages.md): at M2 if the first public preview
advertises a long-running network service, since the godfile's section 8 makes "at least
a minimal supervised fault boundary" a preview requirement in that case, and otherwise at
M6 with multicore and actors. Either way the table in
[docs/design/interactions.md](../design/interactions.md#unified-failure-domain-table)
is law from this record. A project pinned to a language level that predates the construct
experiences nothing: `supervise` is a name today and no program compiles with it, so
giving it meaning later is [ADR-0122](0122-the-freeze-covers-what-compiles.md)'s third
case and needs no migration epoch ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

> **Resolved 2026-09-06.** The owner decided that the first public preview advertises a
> long-running network service, so the condition above is met and the construct lands at
> M2 as G-090 in the [program map](../../ROADMAP.md#m2-authority-package-and-interop-vertical-slice).

## Acceptance

Now: [docs/design/interactions.md](../design/interactions.md#unified-failure-domain-table)
carries the sixteen rows with no blank cell, bound by [`crates/wizc/tests/program.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/program.rs)
(`failure_domains_have_one_meaning`) in this slice.

Research gate: G-090's fixture set at the milestone that lexes `supervise`: a request
handler whose bug ends one request and no other; a plugin; an actor; a nested supervisor;
resource cleanup across a supervised panic; cancellation delivered into a supervised body;
and a repeated crash that exhausts an explicit restart limit and stops. Each fixture also
asserts that the same program without `supervise` still exits with code 1, which is how
the gate shows ordinary code cannot catch a panic.

## Rationale

The distinction that does the work is between *resuming* a failed computation and
*observing* that it failed from outside. Erlang and OTP made the second one an entire
discipline: a process crashes, its state is gone, and a supervisor with an explicit
restart strategy and intensity limit decides what happens next. That is the design that
has kept telephone switches running, and its two load-bearing rules are the two this
record keeps: the crashed thing is never patched back to life, and the supervisor is a
different thing from the crashed thing. Trio's nurseries, which
[spec/11](../spec/11-concurrency.md) already follows for cancellation, supply the scope
shape; a supervised domain is a nursery whose owner is allowed to look at the corpse.

Keeping "a panic is not catchable" is not a concession to the old text. It is what makes a
panic worth having. A panic is the compiler's promise that a bug stops here, with every
invariant of the failed computation left unobservable, and every `assert` and every
overflow trap in the corpus depends on that promise. A catchable panic is an exception,
and spec/07 already found that an exception system on nearly every function proves
nothing.

The structured outcome earns its place because a crash is a chain, not an event.
[ADR-0082](0082-linearity-is-structural.md) already builds the chain (a primary failure,
cancellation, cleanup, suppressed failures in order) for the process-level report; the
supervisor receives that same chain as a value rather than as text on stderr. Inventing a
second, smaller report for the supervised case would be two mechanisms for one job.

Restart limits and backoff are library policy because the runtime cannot know whether the
third restart of a handler in a second is recovery or a loop, and a default it picked
would be the hidden timeout ADR-0082 refuses to invent for cleanup. Never replaying
external effects follows from the table: an effect that crossed the runtime driver
happened, and a restart that repeated it would be a second happening the program did not
write.

## Revisit if

- A program needs to observe a child's partial state after its panic: a value the body
  owned at the moment of the bug that the supervisor must read to recover. This record
  forbids it, and the answer is to move that value out of the body before the operation
  that can fail, through a channel or a transfer, so that it is owned by the survivor. A
  program where that restructuring is impossible, recorded with its fixture, is what would
  reopen the "discards private state" rule.
- The G-090 fixtures show a policy the four cannot express, for instance an escalation
  that depends on the fault's payload. The replacement is a fifth policy by record, not a
  hook that runs user code inside the failed domain.
- A native-boundary design under [ADR-0128](0128-there-are-two-foreign-boundaries.md)
  gives trusted native code a domain smaller than the process. The table's native-crash
  row would then change by record, and this record's supervisor would cover it unchanged.

**Amended 2026-11-09.** [ADR-0198](0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) implements this record. The outcome is `Result<T, Fault>` with a `Fault` that carries the chain, which answers the second rejected alternative; the one policy is `supervise restart(limit: n) { ... }`; one-for-one and one-for-all are composition, so the ROADMAP decision point "Restart strategies" closes as "neither". The FD-08 cell "Catch, convert, or restart" in the failure-domain table is amended there, so a child's resource limit is supervisable (C11). The actor fixture in the acceptance list joins at M6, as the ROADMAP row says; the other fixtures land at M2.
