# ADR-0198: A supervised body is a task and its fault is a value

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0203](0203-eight-corrections-close-the-m2-audit.md)
- Extends: [ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) (this record builds
  the construct it decided), [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (a resource
  limit is supervisable), [ADR-0082](0082-linearity-is-structural.md) (the one unwind)
- Amends: [ADR-0056](0056-reserved-ledger.md) (`supervise` is spent),
  [design/interactions.md](../design/interactions.md) (the FD-08 "Catch, convert, or restart" cell, and
  the FD-02, FD-03 and FD-12 cells), [spec/07](../spec/07-errors.md) and
  [spec/11](../spec/11-concurrency.md) (the "not supervision" sentences)

## Problem

ADR-0130 decided that exactly one construct may draw a fault domain smaller than the process, named it
`supervise`, and left its outcome, its policy and its edges as a sketch. Three contradictions stand
between that sketch and an implementation.

**C11, the budget row forbids what the child row plans.** FD-03 in
[design/interactions.md](../design/interactions.md) (line 19) covers "Child panic, or accepted G-027
resource-limit failure" and ends "Current: not catchable. Planned: a supervisor outside the failed scope
chooses policy". FD-08 (line 24), execution-budget exhaustion, ends "The host may choose another declared
budget for a fresh run; no guest catch, continuation of failed frames or automatic replay", with replay
"Only an explicit fresh execution". ADR-0137 (line 154) says "No `supervise` implementation is part of
this slice", [design/concurrency.md](../design/concurrency.md) lines 84-87 say a child resource limit "is
not supervision or a guest `Result`", and [spec/07](../spec/07-errors.md) lines 221-222 say "This does not
implement future supervision". Read together, a supervisor could contain a child panic and not a child
that recursed too deeply, although a service must survive a request that recurses too deeply. The
three prohibitions in FD-08 (catching, resuming a failed frame, automatic replay) are not things a
supervisor does.

**C12, the sketch returns what the record rejected.** ADR-0130's program matches `Err(fault)` from
`supervise { route(req) }`, and its Rejected list kills "Untyped links or a bare `Result` of the panic"
because the bare form "reports the first symptom and loses the chain" and "has no place for a policy".
The outcome has to be a `Result` for `match` and `try` to read naturally, and it has to carry the chain.

**The strategy question is open.** The ROADMAP decision point "Restart strategies: whether one-for-one
and one-for-all restart belong to the language, the standard library, or neither" is assigned to the
record that builds `supervise`, and so is the syntax of the policy.

**The body's ownership is unstated.** ADR-0130 says the body "discards every value the body still owned".
If the body runs on the supervisor's own frames, the supervisor's values are indistinguishable from the
body's, and a deep recursion in the body spends the service's call budget.

## Program

[examples/v0.3/http_service.wzi](../../examples/v0.3/http_service.wzi) is the accepted program, and
ADR-0130's account of it stands: one out-of-range index in one handler ends every connection. With the
construct decided here, the handler is:

```wzi no-parse
fn handle(req: Request) -> Response {
    match supervise restart(limit: 2) { route(req) } {
        Ok(response) => response
        Err(fault) => http.internal_error(fault.summary())
    }
}
```

The same body without `supervise` still exits with code 1, and so does the program when `route`
overflows the call-depth budget; with it, the request is retried twice from a clean entry and then
answered with a 500, and no other connection notices. [evals/backend-artifact-store/main.wzi](../../evals/backend-artifact-store/main.wzi)
is the service crucible that gains failure injection inside a supervised domain.

## Decision

**`supervise [policy] { body }` runs its body as the single root child task of a domain scope and
evaluates to `Result<T, Fault>`, where `T` is the body's value and must be `Transfer`.** The grammar is
that of `while expr block`: an optional policy expression, then a block. `supervise` is a spent word
([ADR-0056](0056-reserved-ledger.md)). With no policy the body runs once and a failure is returned; the one
policy is `restart(limit: n)`, a call that yields an opaque prelude `Restart` value, so `restart` is an
ordinary prelude function and not a word. The body runs through the spawn path, not on the supervisor's
frames: captures follow `spawn`'s rule (a `Copy` capture is copied and a `Transfer` capture is moved), so
"discards every value the body owned" is structural, and the body has a fresh guest-call count, so a deep
recursion cannot spend the service's budget. A failure of the body reaches the supervisor as
`[R-CHILD-FAIL]` after quiescence with its typed cause, is delivered through `[R-DOMAIN-FAIL]` as `Err`,
and the failed stack is never resumed. A fault's kind is a closed vocabulary, `FaultKind { Panic,
ResourceLimit, ComponentTrap }`, and the construct contains all three; a native crash (FD-13) is not
contained, and cancellation (FD-04) is not a fault: cancellation delivered to the supervisor reaches the
body as sibling-style cancellation and the expression yields no value, so FD-04 stays unconvertible.
`Fault` is a prelude `pub opaque` `Data` type with `kind() -> FaultKind`, `message()`, `summary()`,
`report()` (today's stderr rendering, with the redaction of G-134), `site()`, `incarnation()`,
`restarts()`, `suppressed()` and `propagate() -> Never`, which re-raises the retained chain with the
supervisor's site appended. To convert, write `Err(fault) => Err(MyError.Internal(fault.summary()))` or
conform `Fault` to `ConvertsTo` so that `try supervise { ... }` reads; to stop, return; to propagate,
call `propagate`. `restart(limit: n)` re-enters the body's thunk as a fresh task, up to `n` more times,
and then returns the last incarnation's fault with `restarts()` equal to `n`; it requires `Copy` captures
(`error[restart-needs-copy-captures]`) because a moved capture does not survive its first incarnation,
and it never replays an effect the earlier incarnation performed. There is no clock, window or backoff
in M2: a restart window needs the clock capability and arrives when a program asks
([ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md)'s rule), and the runtime never invents a
default ([ADR-0130](0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md), "never a default the
runtime invents"). One-for-one and one-for-all enter neither the language nor the library: one `supervise`
around a `scope` of spawns is one-for-all, because the scope already cancels the siblings, and one
`supervise` per child is one-for-one. Incarnations never overlap and are fenced structurally, since an
incarnation is a fresh task, a handle cannot leave its scope, and `Fault.incarnation()` and the trace carry
the number. Nested supervisors are ordinary expressions inside a body task. This closes C11: the FD-08
cell "Catch, convert, or restart" becomes "In a child, the typed cause reaches the owner under FD-03,
where a supervisor may apply policy; at the root, the host may choose another declared budget", and the
"not supervision" sentences in design/concurrency.md and spec/07 are removed.

## Rejected

- **A catchable panic**, a `catch` or `recover` any function may write. ADR-0130's reasoning holds: the
  code that catches is a frame of the computation that failed, so every broken invariant becomes its
  problem. A supervisor drew the domain from outside and receives only the fault.
- **A bare `Err(panic)`, or a `join()` that returns it.** ADR-0130 killed it for losing the chain and
  having no place for a policy; `Result<T, Fault>` keeps the `match` and `try` shape and carries the chain.
- **A `Supervised<T>` type**, a handle for a supervised task that is joined later. It adds a second handle
  beside `Task<T>` with its own linearity, cancellation and join rules, and a supervised body has to be
  awaited by the code that drew the domain anyway, which is what the expression form says in one place.
- **`one_for_one` and `one_for_all` as policies.** A language keyword for each makes the language own a
  topology the program already writes: the scope is the group, and `supervise` per child is the
  individual. A library would hold the same two lines.
- **A restart window or backoff now.** Both need a clock, and the clock is a capability of G-070. A
  default would be the hidden timeout ADR-0082 refuses to invent for cleanup.
- **Running the body on the supervisor's frames.** It leaves "discards every value the body owned"
  unstated and lets the body spend the supervisor's call budget; the child task makes both structural for
  free.

## Interactions

- **Memory.** The body's captures follow `spawn`: `Copy` copied, `Transfer` moved. A failed incarnation's
  values are reclaimed by the one unwind; a value already handed off through a completed send, a returned
  `join()` or a transfer belongs to its receiver
  ([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)). `Fault` is `Data`, so it may be sent.
- **Effects.** `supervise` is not an effect. The body's inferred facts join the enclosing function's as a
  `scope` body's do; a panic remains untracked as an effect (spec/07).
- **Authority.** A restart re-enters the body with the capabilities it captured; nothing is minted or
  widened ([ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)). A capability denial is
  FD-11, a request failure, not a fault the supervisor can see, and a supervisor never converts one into
  the other.
- **Concurrency.** The body is a task in a scope: first failure is primary, siblings are cancelled, the
  domain reaches quiescence, and then the result is delivered, so incarnations never overlap. A child's
  resource limit reaches its owner under FD-03 where a supervisor may apply policy
  ([ADR-0137](0137-call-depth-is-a-declared-execution-budget.md)). Cancellation of the supervisor is not
  a fault. The determinism contract of ADR-0083 does not extend through a returned fault.
- **Tooling.** `Fault.report()` renders as the stack trace does today; the trace and observation events
  carry the incarnation number and restart count; `wzi explain` names the domain a fault ended.
- **Native and component boundaries.** A component trap is a supervisable fault with kind
  `ComponentTrap` (FD-12,
  [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)); a panic or limit
  inside a native callback is the call's pending fault and is supervisable once it re-raises at the call
  site ([ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)); a native
  crash is not.
- **Self-hosting.** The compiler and first-party tools need no supervisor; the bootstrap subset excludes
  the construct ([ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md)), and the service
  loops gain it when the per-request model of G-028 does.

## Migration status

Pre-baseline, landing at M2 under [ADR-0126](0126-stability-is-earned-in-stages.md), as ADR-0130's
resolved note decided. `supervise` is an identifier today, and no `.wzi` file in the tree uses it as one,
so reserving it reinterprets no compiled program
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). The row is declarable only after
G-134 holds, which is G-090's row dependency. A pinned project experiences nothing until it writes the
word; a project that had named something `supervise` renames it.

## Acceptance

- `crates/wizc/tests/supervise.rs` with fixtures (task C5), each carrying its unsupervised twin that
  exits 1: a request handler whose bug ends one request and no other; a plugin; a nested supervisor;
  resource cleanup across a supervised panic; cancellation delivered into a supervised body; a repeated
  crash that exhausts `restart(limit: 2)` and returns `Err`; a deep-recursion resource limit that the
  service survives; a component trap and a native-callback fault (paired once those records land). The
  checker tests refuse a restart over non-`Copy` captures and a non-`Transfer` result. The actor case
  joins at M6.
- `evals/backend-artifact-store/main.wzi` and its test: failure injected inside a supervised domain, the
  other requests complete.
- [`crates/wizc/tests/core_law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/core_law.rs): `[S-SUPERVISE]`, `[R-SUPERVISE]`, `[R-DOMAIN-FAIL]` and `[R-RESTART]`
  are in `docs/formal/core.md` with `core-index.md` rows; `[G-SIGNAL]` gains `component-trap`.
- [`crates/wizc/tests/program.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/program.rs) (`failure_domains_have_one_meaning`) passes with the amended FD cells.

## Rationale

Erlang's supervisor behaviour is the model ADR-0130 already follows: a crashed process is never patched
back to life, and a supervisor with an explicit restart strategy decides what happens next
([OTP design principles](https://www.erlang.org/doc/system/sup_princ.html), `cited`). Its strategies,
`one_for_one` and `one_for_all`, are choices about which processes share a fate, and in a structured
language that is already the scope. Trio's nurseries, which spec/11 follows, supply the shape. Java's
structured concurrency (JEP 505, JDK 25) keeps a fixed fork-join shape, and the criticism that this limits
it is the reason `supervise` wraps an arbitrary body and not a fixed set of subtasks.

The shape that follows is small. Making the body a child task reuses the capture rule, the budget, the
quiescence wait and the unwind that already exist, so supervision adds one expression and no mechanism
(`specified` in Core, to be `tested` by the fixtures). The resource-limit change is a reading and not a
new power: FD-03 already named a planned supervisor for that cause, and what FD-08 forbids a supervisor
never does.

## Revisit if

A program needs a restart window or backoff and has a clock capability to express it, which adds a policy
by record, not a hook that runs user code inside the failed domain; a program needs the failed body's
partial state, which ADR-0130's revisit clause covers; or one-for-one over a dynamic set of children
proves clumsy to write with `scope`, which would reopen a library helper and not a keyword.
