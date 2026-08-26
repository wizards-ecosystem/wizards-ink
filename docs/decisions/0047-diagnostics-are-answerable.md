# ADR-0047: A Warning Must Be Answerable in the Language

- Status: accepted
- Date: 2026-08-25

## Problem

Wizzy has no attributes, annotations or pragmas, so no diagnostic can be silenced. That
position is defensible and was written down nowhere, which means the next person to add a
warning would discover it by accident — or add one that cannot be answered at all.

The current set is two warnings, and each has an escape hatch **in the language** rather
than a directive *about the compiler*: `let _ = risky()` for a discarded value,
`for _ in 0..n` for an unwanted binding, and writing the code for `???`.

A second question sits inside the first. `warning[unused-binding]` fires on locals and loop
binders, while `unused-result` is an **error** — discarding a value is fatal, binding one
and ignoring it is not. And `_name` means nothing: `let _unused = 42` warns exactly as
`let unused = 42` does, so a convention that reads as "deliberately unused" is not one.

## Decision

**No diagnostic can be suppressed, in this or any version. There will be no attributes,
annotations, pragmas or comment directives.** The rule this imposes on every future
diagnostic:

> A diagnostic that cannot be answered in the language cannot be a warning.

"Answered" means the author can write something that says *I meant this* — not that they
can comply. `_` answers an unused binding; complying by renaming does not count.

Two consequences are taken now.

**1. `unused-binding` stays a warning, and `_name` silences it.** A name whose first
character is `_` is deliberately unused. It binds normally and may be referred to; it
simply does not warn. `_name` is lowercase-class for
[ADR-0055](0055-naming-is-checked.md) — `_Name` is an error.

**2. `unused-result` stays an error, and the asymmetry is intended.** The two have
different jobs. `unused-result` closes a newline-inference hole
([ADR-0014](0014-newline-termination.md)): a stray `-c` on its own line must be an error,
never silent dead code. `unused-binding` is a warning because a body being written is *in
progress*, which is the same reason `???` is one. `wzi check --deny-warnings` supplies the
CI teeth.

Parameters and `resource` bindings remain exempt, and the exemption extends to every name a
parameter pattern binds ([ADR-0046](0046-binders-are-patterns.md)).

## Rationale

The alternatives were Rust-style attributes, comment directives, and leaving the question
open.

Attributes are fully general and would later serve deprecation, inlining and test
configuration. They were refused because generality is the problem: an allow-attribute
accumulates. A 2023 study of suppression usage across ecosystems found heavy use,
attributed substantially to warnings that fail to explain what they want — a defect a
suppression syntax lets an author paper over instead of fix. Attributes also spend a
reserved character, which [ADR-0056](0056-reserved-ledger.md) declines to do.

Comment directives were refused because [ADR-0007](0007-comments-doc-comments.md) treats
comments as text the compiler does not read, and a directive makes them a second, unparsed
language inside the first.

Leaving it open was refused because the constraint is the valuable part. Without it, the
first unanswerable warning to land decides the question by accident.

Go is the closest precedent and the strongest: an unused variable or import is a hard error
with no suppression anywhere in the language, and `_` is the whole answer. Wizzy takes the
same structure with a softer severity, because Go's error is its most-reported annoyance
and the reason is that it fights mid-edit work. `--deny-warnings` gets the same result
without that.

The rule has already done work. It ruled out enforcing naming conventions as a warning —
there is no way to write "this name is deliberately not snake_case" — which forced
[ADR-0055](0055-naming-is-checked.md) to choose between an error and nothing. It also ruled
out a lint suggesting the condition-loop form, which is why
[ADR-0061](0061-loops-and-matching-stand.md) records "keep" rather than a diagnostic.

## Revisit if

A diagnostic is wanted that is genuinely valuable, genuinely not an error, and genuinely has
no in-language answer. The correct response is to find the missing language construct — the
thing an author would write to say they meant it — and add that. Adding a suppression
syntax instead is a superseding ADR, and it should explain why the missing construct could
not be found.
