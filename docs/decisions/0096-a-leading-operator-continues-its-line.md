# ADR-0096: A Leading Operator Continues Its Line

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0053](0053-line-continuation.md), [ADR-0060](0060-formatter-frozen.md)

## Problem

[ADR-0053](0053-line-continuation.md) accepts a leading `.` and `?.` as continuing the line
before, and argues the case at length: adding a link touches one line in the leading form
and two in the trailing one, commenting out the last link leaves a dangling operator,
reordering is a pure line move, and leading operators align at a constant column so the
shape reads from the left margin. It then records that "the trend over fifteen years is
one-directional" and lists nine languages.

None of that reaches the operators the argument is actually about. A line beginning with
`&& ready` is `error[expected-expression]`, and `wzi fmt` wraps a long boolean chain by
leaving a **trailing** `&&` on the line above:

```wzi
alpha && beta && gamma && delta && epsilon && alpha && beta && gamma && delta &&
    epsilon
```

So the chapter's reasoning and the formatter's output disagree, and a catalogue record
names the friction. Every one of ADR-0053's four mechanical arguments applies verbatim to
`&&`: commenting out the last conjunct leaves a dangling `&&`, which is a syntax error
rather than a nuisance.

## Decision

**A line beginning with an operator that cannot begin an expression continues the line
before it, and `wzi fmt` writes that form.**

```wzi
let ready = alpha
    && beta
    && gamma

let total = base
    + surcharge
    - discount
```

- The continuing set is every infix operator except `..` and `..=`, which are excluded
  because `..` *can* begin something: it is the rest-pattern marker inside a struct
  pattern, where a newline is already significant.
- `-` needs no exception. [spec/01](../spec/01-lexical.md)'s whitespace rule already settles
  it: `-c` flush against its operand is negation and starts a new statement, `- c` spaced is
  subtraction and continues the line, and `error[ambiguous-minus]` already teaches the
  difference. `+`, `*`, `/` and `%` have no prefix form at all, `&&` and `||` are two-
  character tokens that the single-character `&` and `|` cannot be confused with, and no
  comparison can open an expression.
- **`wzi fmt` writes the leading form**, whichever the author typed, which is a fourth
  rider on [ADR-0060](0060-formatter-frozen.md) beside the one ADR-0053 already added for
  dots. The freeze is on *configurability*, and this adds no option.

**No valid program changes meaning.** A line beginning with a spaced binary operator is a
parse error today, so every program this newly accepts is one the compiler currently
rejects.

## Rationale

The evidence ADR-0053 gathered is the evidence here, and it points the same way with one
addition that is worth naming because it is the strongest citation available. **PEP 8
reversed its own guidance** on this exact question: it used to recommend breaking after a
binary operator and now recommends breaking before one, citing Donald Knuth's typesetting
work, because in the trailing form "the eye has to do extra work to tell which items are
added and which are subtracted". That is a language committee changing its mind in the
leading direction after having shipped the other, which is a stronger signal than a language
that only ever had one.

The tools agree. rustfmt, Black, SwiftFormat and ktlint all write the operator at the start
of the continuation line. Go writes trailing, and does so because automatic semicolon
insertion forces it, which is a constraint rather than a preference and is the same reason
JavaScript's older style guides did.

**Moving the formatter is the part that needed the argument, and the corpus settled it.**
Reflowing is what makes a formatter change expensive, and exactly one line in the whole
corpus wraps on a binary operator today. A change that costs one line and removes a
contradiction between a chapter and the tool that implements it is not the churn
[ADR-0060](0060-formatter-frozen.md) exists to prevent; leaving the formatter alone would
have kept `wzi fmt` writing the form its own governing record argues against.

Excluding `..` rather than finding a rule that includes it was deliberate.
[ADR-0066](0066-one-symbol-one-job.md) already records that `..` carries two jobs and that
the two never appear in the same position — except that a continuation would put them
there, since a struct pattern separates its fields by newlines. The exclusion keeps
`..`'s two readings apart, which is the condition ADR-0066 accepted them under.

## Revisit if

A program wants to wrap a range across lines often enough that `..`'s exclusion is the
reported obstacle. The answer would be to require the continuation `..` to be flush against
its right operand, the way `-` is disambiguated, rather than to make the rest-pattern
spelling ambiguous.
