# ADR-0046: Every Binder Is an Irrefutable Pattern

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0020](0020-simplicity-triple.md)
- Parameter call-label consequences: [ADR-0072](0072-parameter-patterns-without-names-are-positional.md)

## Problem

Wizzy binds names in four places — `let`/`var`, the `for` binder, function and closure
parameters, and `resource` — and the four disagreed about what may appear there.

[04](../spec/04-expressions-and-control-flow.md) specified `for` binder destructuring for
`Map` only. The compiler destructures anything, and
[the generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md) contains two programs
depending on that. Parameters were names only, so a closure receiving a tuple had to
destructure on its first line. And nothing anywhere defined **irrefutable**, which is the
word the whole rule turns on.

Separately, tuple field access (`.0`, `.1`) was deferred with an "in v0.1" that decided
nothing.

## Decision

**Every binding position takes an irrefutable pattern.** `let`, `var`, the `for` binder,
and function and closure parameters. `match` arms are the one place a pattern may be
refutable, which is what `match` is for.

**Irrefutable** is: a name, `_`, a tuple pattern, or a struct pattern — recursively, with
every sub-pattern irrefutable. **Refutable** is: a literal, a range, an or-pattern, or a
variant pattern. A refutable pattern in a binding position is `error[refutable-binder]`,
which points at `match`.

```wzi
let (lo, hi) = bounds(xs)
let User(id, name) = u
for (key, value) in scores { ... }
pairs.map(fn((k, v)) { "{k}={v}" })

for Some(x) in options { ... }        // error[refutable-binder]
```

**A variant pattern is refutable regardless of how many variants its enum has.** A
single-variant enum is not admitted as irrefutable.

**Tuples gain no field access.** `.0` and `.1` do not exist, in this or any version.

Two riders:

- An `inout` parameter is a plain name, never a pattern. There is nothing to write back
  through a destructured tuple.
- The unused-binding exemption for parameters ([ADR-0047](0047-diagnostics-are-answerable.md))
  extends to every name a parameter pattern binds.

## Rationale

The four positions were already one rule in the implementation and four descriptions in the
spec. Naming the rule is what makes `for (n, name) in pairs` and `for x in xs` visibly the
same thing rather than two facts.

Admitting single-variant enums as irrefutable is what Rust does, and it was refused because
it makes the rule type-dependent: whether `for Only(n) in items` compiles would depend on
how many variants `Only`'s enum has *today*, so adding a variant upstream breaks binder
sites elsewhere. That is the action-at-a-distance shape refused in
[ADR-0049](0049-callable-fields.md) and [ADR-0050](0050-construction-and-patterns.md), and
it is refused here for the same reason. A one-variant enum that wants destructuring is a
struct.

On tuple field access: the case for adding it was that the decorate–sort–undecorate idiom
leans on tuples hard, and [ADR-0048](0048-sort-by-key.md) removed that idiom entirely. What
remains is the general argument, and it runs the other way —
[ADR-0020](0020-simplicity-triple.md) keeps tuples minimal precisely so that a thing reached
into repeatedly is given field names. `.0`/`.1` is how tuples become poor structs, and
Wizzy makes the real thing cheap: call-syntax construction, derived `Eq`/`Ord`, value
semantics.

Making parameters patterns is what removes the last reason to want `.0`. It costs nothing:
the checker already binds patterns in three other positions with the same machinery.

[ADR-0072](0072-parameter-patterns-without-names-are-positional.md) completes the call-site
rule: a plain-name parameter keeps that name as its optional argument label, while `_`,
tuple, and struct parameters are positional-only. No label is derived from a pattern.

## Revisit if

A pattern position is found where irrefutability cannot be decided syntactically — which
would mean a new pattern form whose refutability depends on types. The rule would then need
to be stated over the pattern grammar rather than over the pattern's shape, and that is a
superseding ADR rather than an exception.
