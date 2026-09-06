# ADR-0091: `raw` Is a Prefix, and It Is the Only One the Compiler Owns

- Status: accepted
- Date: 2026-08-29
- Supersedes: [ADR-0044](0044-multi-line-strings.md)'s "there is no raw string form"
- Amends: [ADR-0006](0006-string-interpolation.md), [ADR-0056](0056-reserved-ledger.md)

## Problem

[ADR-0044](0044-multi-line-strings.md) refused escape suppression and named the evidence
that would reopen it: text that "needs escape suppression badly enough that `{{`, `}}` and
`\` are the reported obstacle rather than a nuisance". The
[self-hosting rehearsal](../research/archive/pre-bootstrap-readiness-2026-08-29.md) reported
exactly that, twice, from two passes that did not see each other's work.

A compiler is a program about programs, so it embeds source in tests, fixtures, messages
that quote code, and the code it emits. Every `{` and `}` in all of it doubles. ADR-0044
answered that with fixture files, and for a block of embedded source that answer holds. It
does not reach the case the rehearsal actually hit: **a lexer for Wizzy cannot write the
character it is matching on.** `"{"` is unwritable, and the arm that matches an opening
brace must be spelled `"{{"`. There is no file to extract a one-character literal into.

The failure mode is worse than the doubling. An unescaped brace does not report a brace.
The lexer enters hole mode and parses the embedded text as Wizzy, so one missing `{`
produced fourteen cascading errors, one of them `error[no-semicolons]: Wizzy has no
semicolons` pointing *inside a string literal*.

## Decision

**`raw` immediately before an opening quote suppresses escapes and holes. Everything
between the delimiters is content.**

```wzi
let brace = raw"{"                    // one character, not an escape
let path = raw"C:\Users\ada"          // no escape processing
let program = raw"""
    fn main() {
        print("hi")
    }
    """
```

- Both string forms take the prefix: `raw"..."` and `raw"""..."""`.
- Inside a raw string there are no escapes, no interpolation holes, and no `{{`/`}}`
  doubling. `\`, `{` and `}` are themselves.
- A one-line raw string ends at the next `"` and still may not span lines. A raw `"""`
  string ends at the next `"""`. Neither can contain its own closing delimiter, and
  [ADR-0044](0044-multi-line-strings.md)'s delimiter-length answer to that is still not
  taken.
- **Rawness is about escapes and holes; layout still belongs to the `"""` form.** A raw
  triple-quoted string keeps the whole layout contract: the first line ending is not
  content, the closing delimiter starts its line, its indentation is stripped from every
  content line, and LF/CRLF/CR all become `\n`.
- **`raw` is not a reserved word.** It is special only when it touches an opening quote, so
  `let raw = 5` and a field named `raw` keep working. Written with a space,
  `raw "text"` is `error[raw-prefix-touches-quote]` with a machine-applicable fix that
  removes the space, and it lexes as the raw string it obviously is, so nothing cascades.

**`raw` is the one string prefix the compiler owns**, and
[ADR-0006](0006-string-interpolation.md)'s tag namespace loses that name.
[ADR-0056](0056-reserved-ledger.md)'s word ledger gains `raw` as spent.

## Rationale

The decision that matters is that this is a **word, not a character**.
[ADR-0056](0056-reserved-ledger.md) closed the punctuation set and requires a superseding
argument from any feature that wants a character back. Raw strings do not need one.
Rust spells this `r#"..."#` and Swift `#"..."#`, but Wizzy already spells bitwise operations
as functions and verification as clauses, and an identifier immediately before a string
literal is a position the grammar has held open since
[ADR-0006](0006-string-interpolation.md). Taking that position costs a name and no syntax.

**Why `raw` is not simply a tag.** A tag is an ordinary library function that receives a
literal's structure after the lexer has found the holes. Rawness is the decision *not to
look for holes*, which is settled before any tag could run, so no library function could
ever implement it. The prefix slot is shared; the mechanism is not. That is why exactly one
name is taken from the tag namespace and no more.

**Why rawness does not extend to layout.** ADR-0044's insight was that multi-line-ness and
raw-ness are independent, and this keeps them independent in the other direction too.
Indent stripping and line-ending normalization are properties of a delimiter that spans
lines, not of escape processing, and a raw block that dragged its enclosing function's
indentation into the value would be useless for the embedded-source case that motivates it.

**Why not fixture files, which ADR-0044 chose.** They remain right for a block of embedded
source, and this decision does not withdraw them. They cannot hold a single brace, and they
cannot help a program that *emits* text containing braces, which a self-hosted compiler does
every time it prints Wizzy.

**Why raw strings do not interpolate.** A raw string that still interpolated would leave
`{` unwritable, which is the reported obstacle. Building a message that mixes literal braces
with values is `"{a}{b}"` over a raw part and a value, which is the composition
[ADR-0020](0020-simplicity-triple.md) already makes the only way to combine strings.

## Revisit if

A program needs a raw string containing its own closing delimiter. The answer is
[ADR-0044](0044-multi-line-strings.md)'s delimiter-length rule (`""""`), applied to both
forms at once so rawness and delimiter length stay independent, never a second escape
regime inside a raw string.
