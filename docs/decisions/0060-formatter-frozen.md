# ADR-0060: The Formatter Is Frozen — 90 Columns, No Options

- Status: accepted
- Date: 2026-08-25

## Problem

`wzi fmt` has a canonical style — 90 columns, one style, no options, comments and blank
lines carried across — and it is built, idempotent on the corpus, and gated by a test that
formatting never changes a program's syntax tree.

None of that is on the record. It matters now for a reason it did not before: extracting
embedded test programs to fixtures makes `wzi fmt` the **migration engine** for every future
syntax change. A migration engine whose output depends on configuration is not one.

## Decision

**The canonical style is frozen, and `wzi fmt` takes no configuration, in this or any
version.**

- **90 columns.** 4-space indent.
- **No options.** No config file, no width flag, no style switches. `--check` is the only
  behaviour flag, and it changes what `fmt` reports, not what it writes.
- Comments and blank lines are carried across. Line endings and a leading byte-order mark
  are canonicalised.
- Formatting round-trips byte-for-byte and never changes a program's syntax tree. That gate
  stays.

Three riders follow from decisions taken alongside this one:

- Dots are written in the **leading** position, whichever form the author typed
  ([ADR-0053](0053-line-continuation.md)).
- A `"""` body and its closing delimiter are **one unit**: `fmt` may move them together and
  never rewrites the text between them ([ADR-0044](0044-multi-line-strings.md)). Without
  this, reindenting would silently change string contents and break the round-trip gate.
- `fmt` does not rewrite **names**. Naming is checked by `wzi check`
  ([ADR-0055](0055-naming-is-checked.md)), because renaming breaks call sites and a
  formatter must not.

## Rationale

Non-configurability is the same argument already accepted three times over: one canonical
name ([ADR-0055](0055-naming-is-checked.md)), one path separator
([ADR-0056](0056-reserved-ledger.md)), one string syntax
([ADR-0044](0044-multi-line-strings.md)). gofmt's non-negotiability is why Go code looks the
same everywhere; rustfmt's options are a standing source of churn between projects.

The migration argument is the one that makes it more than preference. If two projects format
differently, a syntax migration produces different output in each, and the tool that is
supposed to make a breaking change cheap becomes a source of diff noise instead.

On the width: 90 is unusual — the field clusters at 80, 88, 100, or no wrapping at all. It
was weighed against 100, which matches rustfmt and would suit Wizzy's unusually dense
signatures, since a signature carries types, `inout`, generics *and* a `uses` clause, which
is why continuation rule 4 exists at all. 90 was kept because two files side by side is 180
columns plus diff gutters, which fits an ordinary review pane where 200 does not — and
because reflowing the corpus for a marginal gain is a change with no argument behind it
beyond novelty.

A single width knob was refused. One knob is how a configurable formatter starts.

## Revisit if

A wrapped construct is found that reads badly at 90 and well at 100, often enough to matter
— most plausibly a generic signature with a long `uses` clause. Evidence would be corpus
lines, and the change would be a new fixed width, never a setting.
