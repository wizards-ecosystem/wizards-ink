# ADR-0044: Triple-Quoted Multi-Line Strings

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0006](0006-string-interpolation.md)
- Superseded in part by: [ADR-0091](0091-raw-strings-are-a-word-prefix.md), which reopens
  the raw form as the orthogonal prefix this record named

## Problem

A newline inside a string literal is `error[unterminated-string]`. Every string is one
line, always interpolating, escapes only.

A compiler is largely a program that emits multi-line text — diagnostics, generated code,
golden output, usage banners — and so is every test fixture. The alternative available
today is a list of lines joined, which reads nothing like the text it produces.

[08 — Strings](../spec/08-strings.md) exists to keep Wizzy at one string syntax, and
[ADR-0006](0006-string-interpolation.md) makes interpolation always on. The apparent
tension is that a "raw" string which still interpolates is not raw, and one that does not
is a second string syntax.

That tension dissolves once **multi-line-ness and raw-ness are separated**. They are
independent properties, and only the second is a second syntax.

## Decision

**A string delimited by `"""` may span lines. It is the same string, and it interpolates.**

- Escapes are active, exactly as in a `"` string. `{{` and `}}` remain the brace escapes.
- The newline immediately after the opening `"""` is not content.
- Every line's leading whitespace is stripped to the **column of the closing `"""`**. A
  line indented less than the closing delimiter is an error, not a silent partial strip.
- `wzi fmt` treats a `"""` body and its closing delimiter as one unit: it may move them
  together, and it never rewrites the text between them.

```wzi
fn usage(version: String) -> String {
    """
    wzi {version} — the Wizzy compiler

    USAGE:
        wzi <command> [args]
    """
}
```

**There is no raw string form.** Escape suppression is not added. Reopened by
[ADR-0091](0091-raw-strings-are-a-word-prefix.md) on the evidence this record asked for;
everything else here stands, including that rawness is never a property of `"""`.

## Rationale

Every language that has both multi-line strings and interpolation makes multi-line strings
interpolate: Swift, Kotlin, Scala, C# and JavaScript all do. Python and Rust separate
raw-ness into an orthogonal prefix rather than making it a property of the multi-line form.
So `"""` is not a second string syntax under anyone's reading — it is the same string with
its newline restriction lifted.

Indentation stripped by the closing delimiter's column is Swift's and C#'s rule. It is the
one that makes an indented literal look like what it produces, and it needs no method call
afterwards the way Kotlin's `.trimIndent()` does.

The alternatives were a raw modifier alongside `"""`, a Zig-style `\` line prefix, and
keeping one-line strings.

A raw modifier buys Windows paths and future regexes, and costs a second escaping regime
that every reader has to know. Its strongest justification here was writing Wizzy programs
inside Wizzy strings, and that need is answered by extracting them to `.wzi` fixture files
instead — which is work already scheduled and better in every other way.

The `\` line prefix has a real advantage: no closing delimiter, so nothing inside can end
the literal early and no indent-stripping rule is needed. It was refused for unfamiliarity
and visual weight, which is a weak reason, and it is the alternative to reach for first if
the delimiter rule causes trouble.

Keeping one-line strings was refused because the corpus that will exercise this most —
a self-hosted compiler — is made of the exact text this cannot express.

## Revisit if

A program needs to embed text containing `"""`, or needs escape suppression badly enough
that `{{`, `}}` and `\` are the reported obstacle rather than a nuisance. The first would
be answered by a delimiter-length rule (C#'s `""""`), the second by reopening the raw form
as an orthogonal prefix, never as a property of `"""`.
