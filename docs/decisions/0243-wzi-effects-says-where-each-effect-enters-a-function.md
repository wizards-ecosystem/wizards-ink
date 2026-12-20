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

Provenance answers a security question about the whole call graph: whether authority came
from an ambient primitive, a capture or a parameter. It cannot answer the reader's question,
which is local: which line of this function brings the effect in.

## Decision

1. **Every callable's facts carry `sources`**: one entry per distinct place an effect enters
   the callable's own text, `{effect, kind, name, reason, via, line}`, at its first line.
   `kind` is one of:
   - `call`: a call of `name`, a function, builtin, requirement or function value, that
     exercises the effect;
   - `argument`: a function value passed to `name`, whose parameter `name` calls;
   - `close`: the `close` of resource `name`, with `reason` `owned` (the function owns the
     value when a scope ends or it panics; the line is the binding's), `borrowed` (an `inout`
     parameter, which the frame closes if it panics because a panicking call never writes it
     back; the line is the parameter's) or `handoff` (the value is handed to the call `via`,
     which may close it, as a failed `send` does; the line is the call's);
   - `retained`: a function value the function returns or stores holds the effect, and the
     function does not exercise it. Its effect is not in `inferred`.
2. **Sources are local.** A call names its callee and stops there; the callee's own sources
   are its own. A closure's sources travel with it inside its function, so a closure that
   prints and is then called or passed to a forwarding parameter shows the `print`.
3. **The analysis that infers the summary records them.** Both compilers note a source at
   the point where their walk adds the callee's, the argument's or the cleanup's effects to
   the body, so a source cannot name a reason the summary does not use. A function's
   sources are kept apart from its summary, which callers depend on: a caller never changes
   because a callee's lines did.
4. **One mechanism feeds every frontend.** The field belongs to the callable facts that
   `wzi effects`, `wzi capabilities`, the authority transition, hover, symbols, hole fits and
   the MCP and service `effects` query already share. `wzi effects` prints one indented line
   per effect under each function, and hover lists them under `Sources:`.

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
  own entry already says, and a chain through recursive code has no natural end. Rust's trait
  errors stop at the obligation that names the next item for the same reason.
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
- **Self-hosting:** the compiler written in Wizzy records the same sources, and the recorded
  frontend sessions compare the two.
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
