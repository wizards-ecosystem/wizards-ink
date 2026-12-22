# ADR-0243: wzi effects says where each effect enters a function

- Status: accepted
- Date: 2026-12-19
- Extends: [ADR-0080](0080-uses-projects-nominal-captures.md) (the capture summary keeps
  provenance apart from `uses`),
  [ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md) (one query serves
  every frontend)

## Problem

`wzi effects` named each function's inferred authority and, in `--json`, its origins with a
provenance. It did not say where an effect comes from when the function's own text shows no
use of it, and a reading study found readers who had the tool and still concluded wrongly:

- A function that returns a function value (`noisy` in `s05_retry`) printed
  `inferred: authority-free`, while its JSON listed an `io` origin with `retained`
  provenance. Readers took that origin to mean `noisy` itself carries `io`.
- A function that borrows a resource `inout` (`total` in `s16_postings`, `extend` in
  `s06_lease`) needs `io` because a frame that borrows a resource closes it if it panics.
  The output said `ambient` and nothing about the `close`, so readers kept believing the
  borrower never closes the resource.
- A function that sends a resource on a channel (`pack` in `s08_crates`) needs `io` because a
  failed `send` closes the payload. Readers concluded that channel operations carry `io`.
- A function that calls through a parameter or a written row, or starts tasks, can suspend with
  no `join`, `send` or `receive` in its own text. Five of the six readers of `s05_retry`
  answered that such a function cannot, and two readers of `s07_snapshot` left the end of a
  `scope` out of the places that wait.

Provenance answers a security question about the whole call graph: whether authority came
from an ambient primitive, a capture or a parameter. It cannot answer the reader's question,
which is local: which line of this function brings the effect in.

## Decision

1. **Every callable's facts carry `sources`**: one entry per distinct place an effect enters
   the callable's own text, `{effect, kind, name, reason, via, line}`, at its first line.
   `kind` is one of:
   - `call`: a call of `name`, a function, builtin, requirement or function value, that
     exercises the effect; a callee an `if` or a `match` chooses is one `call` for each branch
     that gives it, while `a ?? b` is one value read through its type and one `call`;
   - `argument`: a function value passed to `name`, whose parameter `name` calls;
   - `close`: the `close` of resource `name`, with `reason` `owned` (the function owns the
     value when a scope ends or it panics; the line is the binding's), `borrowed` (an `inout`
     parameter, which the frame closes if it panics because a panicking call never writes it
     back; the line is the parameter's) or `handoff` (the value is handed to the call `via`,
     which may close it, as a failed `send` does; the line is the call's);
   - `contract`: the callable is the wrapper of a `binding` or `component` member and runs
     foreign code whose contract declares the effect; the line is the member's own. The
     primitive the wrapper calls is never named;
   - `retained`: a function value the function returns, stores or passes on holds the effect.
     It adds nothing to `inferred`; where the function also calls that value, or hands it to a
     callee that takes it through a written row, that call is a source of its own;
   - `scope` and `supervise`: the callable waits for the tasks a scope started, at the line
     where the scope ends, or for the body it supervises.
2. **Sources are local.** A call names its callee and stops there; the callee's own sources
   are its own. A closure's sources travel with it inside its function, so a closure that
   prints and is then called or passed to a forwarding parameter shows the `print`. A value
   records which effects no source places yet, those of a named function or a written row, and
   the call or argument that uses the value places them. Joining two values joins that record,
   so a closure that prints never hides the parameter it may be instead, and a later pass of
   the inference never removes a source.
3. **The analysis that infers the summary records them.** Both compilers note a source at
   the point where their walk adds the callee's, the argument's or the cleanup's effects to
   the body, so a source cannot name a reason the summary does not use. A finished
   function's sources are stored beside its summary and never in it. Callers and rename read
   and compare summaries, so neither changes because a callee's lines or names did. They are
   those of the settled inference, so a fresh check and one that reuses the body agree.
4. **Possible suspension has sources too.** Such an entry carries `behavior: "suspend"` in
   place of `effect`, and `wzi effects` prints it as a `suspend:` line. It is a `call`, an
   `argument`, a `close`, a `scope` or a `supervise`. A started task or supervised body
   suspends on its own stack, so what it waits for is left out and the `scope` or `supervise`
   that waits for it is named. No other behavior has sources: nothing asks a reader to predict
   them. One wait can be listed twice, when a closure that waits is passed to a function that calls
   it, because a value does not record which of its suspensions a source already places.
5. **One mechanism feeds every frontend.** The field belongs to the callable facts that
   `wzi effects`, `wzi capabilities`, the authority transition, hover, symbols, hole fits and
   the MCP and service `effects` query already share. `wzi effects` prints one indented line
   per effect under each function, and hover lists them under `Sources:`.
6. **Another package's callable has no `sources`.** Its private names and lines are not its
   consumers' to read; its `inferred` and declared rows are.
7. **A source carries the effect as it entered.** `inferred` is canonical, so a function that
   reads a file and also exercises `fs` infers `fs` alone, while its source still says
   `fs.read`. `ambient` in a public clause is a declaration and enters nowhere, so it is in
   `inferred` with no source.
8. **Hover says who closes a resource, or nothing.** On a name or a `_` that takes a value
   holding a resource, hover states whether the block closes it, the caller keeps it, it is
   closed on the spot, it is a task's result that the scope closes, or it is the argument its own
   `close` ends. The text follows from the type and how the parameter is passed, the same at the
   declaration and at a use; it is not a second analysis of moves. A false answer is worse than
   none, so hover says nothing of a constructor or another pattern that takes no value, of a name
   inside a closure, a `spawn` or a `supervise` body, and of an aggregate that holds a task or a
   type parameter.

`wzi effects` on `s16_postings` prints:

```text
  total: inferred: io (declared ceiling: io)
    io: closes the Ledger it borrows inout (line 19) if it panics
```

## Rejected

- **A source on each origin.** Provenance is per effect and per path through the call graph,
  so a source would have to be split by provenance at every call. The two answer different
  questions and are kept as two fields.
- **The full chain to the primitive.** Following `close` into `print` repeats what the callee's
  own entry already says, and a chain through recursive code has no natural end. The reader
  follows the name to the callee's own lines when they need the next step.
- **A separate query or flag, such as `wzi effects --why`.** It would be a second answer to the
  same question, computed apart and able to disagree.
- **Recomputing sources from the source text after the fact.** A second walk would have to
  repeat every rule the inference applies (drops on unwinding, forwarding, row flows) and could
  name a reason the inference did not use.
- **Listing every call site.** One entry per distinct source at its first line keeps a
  function that prints forty times to one line; the line is where to start reading.

## Interactions

- **Tool contract:** `sources` is a new field of the callable facts. No consumer checks a
  schema version; [the tooling design](../design/tooling.md#callable-facts-in-queries-and-editors)
  lists the field.
- **Incremental checking:** a function's sources are stored with its retained body result and
  rebound with it; the summaries callers depend on are unchanged.
- **Self-hosting:** both compilers print the same sources, and the recorded frontend sessions
  compare the two. The Rust compiler carries the sources with each function value it walks.
  The compiler written in Wizzy notes them once, in the frame that wrote them, with what each
  function value takes its effects from, and gathers a function's own when its walk settles.
- **Checking, in the compiler written in Wizzy:** the compilers disagreed on these programs,
  and each now has the answer the specification gives.
  - A name in parentheses is called directly, as the bare name is, so `(f)()` has `f`'s summary
    and not that of a function value.
  - A field of a generic struct has its type arguments filled in before the call asks whether
    the field is callable, so `b.run()` is accepted where `run`'s declared type is a type
    parameter.
  - Every function type that an annotation inside a body writes without a row has its row
    inferred, not only an outermost one, so `var fs: List<fn()> = []` takes a function that
    prints and a call of `fs[0]` needs `io`.
  - Naming the function a call reaches closes nothing, so `fn through(a: Loud) -> Loud { hand(a) }`
    needs no `io`; the value a `match` tests is owned while a guard runs, so a guard makes the
    function need the authority of its `close`.
- **Checking, in the Rust compiler:** a value moved out in part closes only what is left of it, so
  `fn part(both: Both) -> Loud { both.a }` needs the authority of `both.b`'s `close` alone. The
  right side of `??` runs only when nothing is left of the option, so
  `fn pick(o: Loud?) -> Loud { o ?? make() }` needs no `io`.
- **Checking, in both compilers:** a `return`, `try`, `break` or `continue` in a guard that leaves
  a resource's own `close` before its argument is taken apart is `resource-close-escape`.
- **Emitted code, in the Rust compiler only:** a struct update that replaces a function field keeps
  the age of its base when it moves it, so the program runs. The compiler written in Wizzy still
  builds an invalid image for most such updates.
- **Soundness:** a variable that no `let` gave its value may hold whatever its type's row
  admits once it is assigned, and both compilers read that row again on every pass, since a
  later line may still add to it.
- **Runtime, memory, concurrency:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). The field and
the printed lines are additions.

## Acceptance

`wzi effects` on the four study snippets says that `noisy` does not exercise `io` and why
`extend`, `pack` and `total` need it. The frontend session `effects sources` replays
`wzi effects` on a program with each kind of source against both compilers, and the existing
effects, capabilities, transition and hover sessions carry the field.

## Rationale

Compilers that infer a requirement explain it with the cause they recorded when they took it
on. rustc's `ObligationCauseCode` records why each trait obligation arose, such as a
`WhereClause` of a named item with its span, and its errors print that cause. GHC's `CtOrigin`
records, for each constraint, the occurrence or construct it arose from, which is what its
"arising from a use of" messages print. A source here is that cause for an effect: a kind, the
item it names and a line, recorded by the inference rather than reconstructed.

## Revisit if

- Readers with the new output still misread where an effect comes from.
- A function's sources grow large enough that one line per effect is unreadable.
