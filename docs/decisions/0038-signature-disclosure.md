# ADR-0038: A Clause Is Written When It Is a Promise

- Status: accepted; inferred public flow summaries are compatibility data under
  [ADR-0084](0084-information-flow-is-not-authority.md)
- Date: 2026-08-24
- Extends: [ADR-0008](0008-effects-dial-3.md), generalizes [ADR-0018](0018-research-pass-refinements.md)'s `suspend` rule
- Closes: the signature-rendering question raised by [ADR-0033](0033-information-flow.md) and [ADR-0036](0036-verification-dial.md)

## Problem

Four machine-maintained clauses now attach to one signature: `uses`
([ADR-0008](0008-effects-dial-3.md)), `fip` ([ADR-0032](0032-shared-acyclic.md)), flow
labels ([ADR-0033](0033-information-flow.md)) and refinements
([ADR-0036](0036-verification-dial.md)), beside effect rows inside function types
([ADR-0037](0037-surface-forks.md) §4). ADR-0033 and ADR-0036 each observed that
rendering had stopped being obvious and needed a design rather than accretion. Neither
decided it, and a fifth clause would have arrived the same way.

Rendered naively, every one of them is written into source by `wzi fix`, and an ordinary
function acquires four generated lines:

```wzi
fn sync(key: Key, url: String) -> Result<(), SyncError>
    uses fs.read, net
    fip
    flows secret -> net
```

That is not the simple source [ADR-0020](0020-simplicity-triple.md) promises, however
good the generator. The machine-maintained experience was supposed to remove writing, not
move it.

## Decision

**A clause is written into source when it is a promise the author is making. Otherwise it
is inferred, shown, and not written.**

One rule, applied to all four:

| Clause | In source | Why |
| --- | --- | --- |
| `uses` | **written** | Public API under [ADR-0034](0034-effect-versioning.md), and the audit surface the whole authority model reads |
| refinements | **written** | A human authors a specification; it is a promise by construction ([ADR-0036](0036-verification-dial.md) §4 keeps specs tiny and human-audited) |
| `fip` | inferred | An allocation *fact*, until someone asserts it |
| flow labels | inferred | A dataflow *fact*, until someone asserts it |

- An inferred clause is **shown, not hidden**: on hover, in `wzi effects`, in the rendered
  documentation, and in the query API. `wzi fix` does not write it into the file.
- Writing an inferred clause by hand turns the fact into a promise, and the compiler holds
  the function to it — an error at the signature when it stops being true, exactly as
  [ADR-0032](0032-shared-acyclic.md) specified for `fip`. That is the only way `fip` or a
  flow label appears in a file.
- `wzi fix` never adds one and never removes a hand-written one. The `dead-effect`
  treatment is the model: a clause the author wrote is the author's.

This is [ADR-0018](0018-research-pass-refinements.md)'s `suspend` decision — *track
internally, never display* — generalized from one clause to the rule that governs all of
them, with the display half corrected: a fact is displayed, it is just not written.

## Rationale

The alternatives were both coherent and both worse.

**Write all four.** Maximum auditability with no tooling required, and the reading a
naive extension of Dial 3 gives. It fails on the thing Dial 3 was for: the point of
machine-maintained clauses was that the programmer stops writing what the compiler
already knows, and four generated lines per signature reinstates the ceremony in the
compiler's handwriting. It also makes every compiler improvement a source diff — the
reuse analysis getting smarter would rewrite `fip` across a codebase, which is churn with
no review value.

**Write only `uses`.** The smallest surface, and it hides the one clause a human actually
wrote. A refinement is a specification; burying it on hover means the promise is not
visible where it was made.

The chosen rule is the only one that survives the question *who is this line for*. A
promise is for the reader and the caller, so it is in the file, versioned, reviewed, and
diffed. A fact is for whoever is asking right now, so it belongs where questions are
asked. It also scales: a fifth machine-maintained clause has an answer before it is
proposed, which is what stops this recurring.

## Consequences

- Signature rendering has one rule instead of four conventions, and adding a clause no
  longer needs a rendering decision.
- `wzi fix` gains an asymmetry it did not have: it writes `uses` and refinements, and
  never writes `fip` or flow labels. The fix-it catalogue says which.
- Hover, `wzi effects` and the documentation renderer become the normative place to read
  inferred clauses, so they are no longer optional surfaces — a fact that is displayed
  nowhere is a fact that was hidden.
- [ADR-0033](0033-information-flow.md)'s "a second machine-maintained clause joins `uses`
  and `fip`" and [ADR-0036](0036-verification-dial.md)'s "a fourth machine-maintained
  signature layer" are both answered: two of the four are written, and the count stops
  being the problem.
- The historical lethal-trifecta lint is superseded by ADR-0084. Flow inference reports
  actual forbidden source-to-sink paths; it does not warn because authorities coexist.

## Revisit if

Readers routinely assert `fip` or flow labels by hand just to see them in the file. That
would be evidence the display surfaces are not where people read, and the answer is to fix
the surfaces — or, if they cannot be fixed, a superseding ADR moving one clause across the
line. It is not evidence for writing all four.
