# ADR-0053: Line Continuation — Both Dot Directions, and `?.`

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0014](0014-newline-termination.md)

## Problem

[01 — Lexical](../spec/01-lexical.md) rule 3 continues a line when the **next** line starts
with `.`. Nothing continues a line that **ends** with one, and `?.` participates in neither
direction.

Two costs, both real.

**The REPL cannot read a chain.** A session commits each entry as it is given, so it must
decide at the newline whether the entry is finished. With leading dots only, that is
undecidable from the text typed so far: the session runs `let t = s`, then sees `.to_upper()`
as a new entry continuing something that has already executed. Until `82e7a2d` it silently
rewrote the executed statement — printing one result while `:source` showed a program that
produces another. The fix was to refuse it out loud, which is correct and is not the same as
working.

**An optional chain cannot break at all.** `?.` is a single token that rule 3 does not
name, so `a?.b?.c` past 90 columns had no legal wrapping; `wzi fmt` refused it until
`c4ba44f` taught it to overflow.

## Decision

**A line ending with `.` or `?.` continues onto the next, and a line beginning with `.` or
`?.` continues the one before it.** `wzi fmt` writes the **leading** form, always.

```wzi
// written, and what fmt produces:
let city = order
    ?.customer
    ?.address
    ?.city

// also accepted, and reformatted to the above:
let city = order?.
    customer?.
    address?.
    city
```

The REPL buffers an entry whose last token is `.` or `?.` instead of committing it.

This is unambiguous: [01 — Lexical](../spec/01-lexical.md) already rules that a trailing
bare `.` is not a float (`1.` is an error), so nothing else can end a line with one.

## Rationale

The written form is not in question. The trend over fifteen years is one-directional:
Rust, Kotlin, Swift, Java, JavaScript, C#, Python, Elixir and F# all put the operator at the
start of the continuation line, and the two languages that started trailing — Ruby and
Scala — migrated. Ruby is the natural experiment: it supported only trailing, gained
leading in 1.9, and its default linter now flags trailing. Nobody has moved the other way.

The reasons are mechanical. Adding a link to a chain touches one line in the leading form
and two in the trailing form, which doubles the diff and pollutes blame on the line above.
Commenting out the last link leaves a dangling `.` in the trailing form. Reordering is a
pure line move in the leading form. And leading dots align at a constant column, so the
chain's shape reads from the left margin — which is the same value
[ADR-0004](0004-try-prefix-errors.md) already bought when it chose prefix `try` over
postfix `?`.

What trailing genuinely buys is forward reading — you learn the line continues before you
leave it — and REPL-readability. Accepting both takes the second without paying for the
diff costs, and `wzi fmt` erases the first difference from any file it has touched.

Accepting two spellings is in tension with [ADR-0020](0020-simplicity-triple.md), and the
tension is resolved the way it already is elsewhere: Wizzy accepts trailing commas, three
line-ending conventions and a leading byte-order mark, and `wzi fmt` canonicalises all of
them. One *written* spelling is the rule; one *accepted* spelling is not.

Admitting `?.` makes the continuation set two tokens rather than one, which was the stated
value of the old rule. They are the same operator family, and the alternative is that the
only unbreakable expression in Wizzy is the one whose entire purpose is chaining. Kotlin,
C# and TypeScript all put `?.` at the start of a continuation line as ordinary style.

## Revisit if

The trailing form appears in real code often enough that readers encounter both spellings
regularly despite `wzi fmt`. That would mean formatting is not being run, which is a
tooling problem rather than a syntax one.
