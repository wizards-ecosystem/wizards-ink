# ADR-0064: The Tag Protocol Is Struck, Not Replaced

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0037](0037-surface-forks.md)

## Problem

A tagged string hands a function the pieces of a string instead of a finished string, which
is how `sql"... id = {id}"` emits a parameterized query and makes injection unwritable, and
how `html"<li>{comment}</li>"` escapes automatically
([ADR-0006](0006-string-interpolation.md)).

[ADR-0037](0037-surface-forks.md) §3 specified what a tag receives, and did two things
wrong.

**It specified an unwritable type.** The shape used *named* enum payloads —
`Other(rendered: String, ...)` — and Wizzy enum payloads are positional
([03 — Types](../spec/03-types.md)). An accepted decision record described a type that
cannot be written in Wizzy.

**It silently dropped two fields.** [08 — Strings](../spec/08-strings.md) had specified a
per-hole record carrying `expr` (the hole's *source text*, `"user.id"`) and `format` (the
spec, `".2"`). Replacing the record with an enum removed both.

The two are coupled: restoring `expr` and `format` while making `Other` positional would put
the same two fields on every variant — `Int(Int, String, Option<String>)`,
`Float(Float, String, Option<String>)`, and so on.

A shape that fixes both was written and verified running: split the per-hole record
(`TemplateValue`: value, expr, format) from a closed scalar enum (`TemplateScalar`) with
positional payloads. The question was whether to ratify it.

## Decision

**ADR-0037 §3's type is struck. No replacement is recorded.**

- [08 — Strings](../spec/08-strings.md) keeps the feature, the `sql` and `html` examples,
  and the injection guarantee.
- It states that the shape a tag receives is designed in the phase that gives Wizzy
  **user-written trait implementations**, and that a protocol which cannot carry a typed
  value is not the protocol.
- Tags remain unimplemented. `sql"..."` is a parse error, exactly as before.

## Rationale

The split itself is correct and is not what was refused. Separating *what kind of value this
is* from *what is known about this hole* is the only shape that repairs both defects without
repeating fields, and it would have been ratified on those grounds.

What stopped it is `Other(String, String)`. A tag receiving a `Date` gets a rendering and a
type *name* — text, not a `Date`. It cannot bind that date as a typed SQL parameter; it must
re-parse the string it was just handed. [08 — Strings](../spec/08-strings.md) claims
*"Wizzy's AI prompt APIs receive typed values the same way"*, and for anything that is not a
scalar, they do not.

That closed enum is not a design conviction. It is the shape the language can express today,
because [ADR-0024](0024-derived-traits.md) forbids hand-written trait implementations and
Wizzy has no typed dynamic value. Recording it as a decision would record a limitation as an
intent.

The project's own rule decides it: *if something cannot be done properly yet, it is not
done — fail clearly and say which phase delivers it.*

Recording it with a stated reopening condition — the pattern
[06 — Pattern Matching](../spec/06-pattern-matching.md) used for `if let`, which worked and
let [ADR-0061](0061-loops-and-matching-stand.md) decide the question on evidence — was the
serious alternative, and it does not transfer. Chapter 6 deferred a *feature* nothing
depended on. `TemplateScalar` is a **wire protocol**: once tags ship, every tag library is
built on it, and changing it is an ecosystem-wide break. Reopening is far more expensive
than it was for `if let`, and there is no pressure to record it — nothing is implemented and
nothing can be, since tags are a parse error.

So the cost of striking is zero and the cost of ratifying is a protocol the record already
knows is compromised.

## Revisit if

User-written trait implementations arrive, or Wizzy gains a typed dynamic value. Either is
the trigger to design the protocol properly, with `Other` carrying a value rather than a
rendering. Ratifying the struck shape before then requires an argument that non-scalar
values genuinely do not need to reach a tag typed.
