# ADR-0072: Parameter Patterns Without Names Are Positional

- Status: accepted
- Date: 2026-08-26
- Amends: [ADR-0021](0021-calls-and-constants.md) and
  [ADR-0046](0046-binders-are-patterns.md)

## Problem

ADR-0046 makes every parameter an irrefutable pattern, while ADR-0021 lets a caller use a
parameter's real name as an optional argument label. A plain-name parameter has one real
name. A wildcard, tuple, or struct pattern may have none or several:

```wzi
fn contains((lo, hi): (Int, Int), value: Int) -> Bool {
    value >= lo && value <= hi
}
```

The accepted records do not say whether the first slot can be labeled, or what that label
would be. Deriving one from `lo`, `hi`, the type, or a field would turn an implementation
choice inside the body into public call syntax.

## Decision

**A plain-name parameter keeps that name as its optional external label. A wildcard or
composite parameter pattern is positional-only.**

```wzi
contains((0, 10), value: 4)       // labels the plain `value` parameter
contains(lo: (0, 10), value: 4)   // error: there is no `lo` parameter label
```

- No binding inside a tuple or struct pattern becomes the pattern's label.
- `_` has no label.
- A composite parameter may have a constant default. It is omitted by the ordinary
  positional/default rules, but cannot be selected or skipped by a label of its own.
- An API that wants a label declares a plain-name parameter and destructures it in the
  body:

  ```wzi
  fn contains(bounds: (Int, Int), value: Int) -> Bool {
      let (lo, hi) = bounds
      value >= lo && value <= hi
  }
  ```

- `inout` remains restricted to a plain-name parameter by ADR-0046, so its label remains
  that name.
- Every name a parameter pattern binds is a parameter for unused-binding diagnostics.
- First-parameter overload resolution continues to use the parameter's type. Whether the
  pattern exposes a label does not select an overload.
- Closure parameter patterns follow ADR-0046, but function values do not carry argument
  labels; this decision adds no label metadata to function types.

Tooling renders the written pattern in a signature and represents its external label as
optional data. It does not manufacture a sentinel or an internal name for positional-only
parameters.

## Rationale

The label is part of a function's calling interface. A name introduced only to use a
destructured component is not. Treating the first bound name as the label would make
reordering `(lo, hi)` to `(hi, lo)`, replacing a tuple with a struct pattern, or changing
which component is ignored silently break callers.

New label syntax was refused. A named parameter followed by one `let` already expresses
the case where the whole value deserves an API name, and adding a second name to every
parameter would make the common declaration heavier to serve only composite patterns.

Positional-only composite parameters also keep one mechanism per job: patterns describe
how a value is opened; parameter names describe how a call may label the whole value.

## Revisit if

A public API needs both a whole-value label and parameter-position destructuring often
enough that the one-line body destructure is material noise. A superseding record must
compare concrete programs and define explicit label syntax; it must not infer a label from
the pattern's bindings.
