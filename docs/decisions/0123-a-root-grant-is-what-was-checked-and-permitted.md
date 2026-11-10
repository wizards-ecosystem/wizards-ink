# ADR-0123: A Root Grant Is What Was Checked and Permitted

- Status: accepted
- Amended by: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (bounds are stored per root entry; test blocks may receive a root), [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) (the scoped-grant grammar)
- Date: 2026-09-03
- Extends: [ADR-0009](0009-layered-authority.md),
  [ADR-0081](0081-opaque-types-seal-construction.md)

## Problem

[ADR-0009](0009-layered-authority.md) gives launch flags one job: shrink the root
capability before `main` sees it. [design/authority.md](../design/authority.md) states the
equivalence normatively: `wzi run --allow net:H` ≡ wrapping `main` with
`caps.with(net: caps.net.host(H))`.

Neither says what the root then *contains*, because until now nothing held it. Layer 3 was
a preflight that answered yes or no and threw the answer away. Introducing a real root
value forces the question, and the two readings differ:

```text
main's inferred ground effects: fs.read
launch flag:                    --allow fs

A. root = fs.read      the entry was checked to need exactly this
B. root = fs           the command line said this
```

Reading B also has no answer for the ordinary case. `wzi run app.wzi` with no flags grants
"everything the program declares", which is not a set but the absence of a bound. A
root built from it would either be empty, and wrong, or carry every effect the compiler
knows, and be an authority nobody asked for.

The question is not cosmetic. Attenuation is the next slice, and every narrowing operation
starts from what the root holds. A root that carries `fs` because a flag was spelled
loosely is a root from which `caps.fs.write` can later be derived: authority no check ever
proved the program needed, arriving through a command line that meant to *restrict* it.

## Decision

**A successful launch materializes the root grant as exactly the ground effects the
checked entry needs and the allowance covered, canonicalized.**

The rule, in order:

1. Read the selected `main`'s inferred ground effect set.
2. Refuse the launch, before execution, if the allowance does not cover every one of them.
3. Materialize exactly those effects, not the allowance's spelling.
4. Canonicalize: sorted, deduplicated, one representation per grant.

Consequences, each of which is a test:

- No flags produce the exact authority the checked entry requires, and nothing more. "No
  flags" is a launch like any other, not an absent one.
- `--allow fs` on a program that reads covers the checked `fs.read` and grants no
  `fs.write`, because no check ever asked for one.
- `--deny-all` admits an authority-free entry and gives it an empty root.
- Broader, redundant, or reordered flags produce an identical root. The command line
  selects between refusal and one canonical grant; it does not shape the grant.
- Requested authority only ever shrinks, which is what
  [ADR-0009](0009-layered-authority.md) already promised.
- A scoped grant stays refused rather than widened. Narrowing to one target is still a
  capability operation, and this decision adds a root, not attenuation.

**The root is launch input, not a runtime operation.** Constructing it emits no effect-trace
event, consumes no entropy, makes no scheduling decision, and touches no host state, so
production, simulation, and replay receive the same immutable value from outside the
driver boundary ([ADR-0083](0083-one-runtime-driver.md)).

**The value is an ordinary opaque nominal.** `Caps` is a compiler-owned `pub opaque struct`
in the prelude, sealed by [ADR-0081](0081-opaque-types-seal-construction.md)'s general
mechanism rather than by a rule written for capabilities. It is `Copy`, and derives none of
`Show`, `Eq`, `Ord`, `Hash`, or `Data`.

## Rationale

Reading A is the only one that keeps the two halves of the design honest at once.

The manifest is already computed from *inferred* effects rather than declared ones, which
is what makes `wzi capabilities` impossible to overstate authority into. A root built from
the command line would be the first place in the system where authority came from
something a person typed rather than something the compiler proved, and it would diverge
from the manifest the moment a flag was written loosely: the same program reporting
`fs.read` and holding `fs`.

It also makes the root a function of the program rather than of the invocation, which is
what a capability value has to be for attenuation to mean anything. Two launches that both
succeed hand `main` the same authority; the flags decided *whether* it starts, and the
check decided *with what*. Under reading B, `caps.fs.write` would exist or not depending on
how a shell line was spelled, and no diagnostic could explain the difference.

The cost is that a flag is now strictly a filter. `--allow fs` cannot pre-authorize a
future `fs.write` the program does not yet perform, and that is the intended loss: authority
that no check requires is authority nobody can account for. A program that grows an
`fs.write` call earns the grant by being checked again, which is where every other authority
fact in this language comes from.

Materializing least authority now rather than at the attenuation slice is deliberate. The
alternative, shipping a root that carries the allowance and narrowing it later, bakes the widest
possible value into the one place that cannot be narrowed afterwards, since nothing above
the root can subtract from it.

## Revisit if

> **Correction, 2026-09-03:** the third bullet below first read that `wzi test` and
> `wzi repl` "neither take `--allow`, and both reach the full host surface." That was true
> when this record was drafted and false when it was committed: narrowing had landed on
> both in the meantime. The trigger stands; its example did not.

- A program needs authority its entry's inferred effects do not name. The candidate case is
  dynamic loading, where the code that will use a capability is not in the call graph when
  the root is built. The answer there is a declared requirement the compiler can check, not
  a looser root, but it is a real gap and this is where it would surface.
- Attenuation's representation makes the canonical effect-path list the wrong contents for
  the value. The rule above is about *what authority the root stands for*; how it is stored
  is an implementation choice this record does not fix.
- A launch surface appears that has no checked entry to read effects from, and needs a root
  anyway. This trigger has already fired once, and the answer was to mint nothing. `wzi
  test` and `wzi repl` take the same two flags, but their requirement is not `main`'s: a
  test run reads the union of the selected test blocks' ground effects, and a session reads
  what the clause its generated `main` would earn. Neither receives a root, because a test
  block takes no arguments and nothing in the language constructs a `Caps`, so narrowing
  there stays a preflight over ambient authority. A surface that needs the value rather than
  only the check is what would reopen this.

**Amended 2026-11-09.** [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) stores a scoped bound as text on the root entry, which is the representation change the second Revisit bullet anticipates, and lets a test block receive a root minted from that block's ground effects, which is the third bullet's trigger. [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) gives the scoped grants their grammar. What the root stands for is unchanged.
