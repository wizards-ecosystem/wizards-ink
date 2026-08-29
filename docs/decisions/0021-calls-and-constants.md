# ADR-0021: Operators Stay Built-In; Optional Labels; Constant Defaults; Top-Level `let`

- Status: accepted; decision 2's overloading clause superseded by
  [ADR-0037](0037-surface-forks.md) §2, and decision 4's top-level naming
  convention superseded by [ADR-0074](0074-top-level-let-uses-value-case.md);
  direct-call labels/defaults clarified by
  [ADR-0079](0079-one-explicit-type-application.md)
- Date: 2026-08-23

## Problem
A systematic simple-and-powerful sweep (continuing ADR-0019/0020) found four undecided
forks: operator overloading, argument labels, default parameter values, and module-level
constants (a spec gap).

## Decisions

**1. No operator overloading — operators never run user-written code.** Arithmetic
operators (`+ - * / %`) are built-in and purely numeric (Int/Float), forever
monomorphic. Comparison (`== != < <= > >=`) is **structural**, supplied by the
compiler's auto-derived `Eq`/`Ord` (ADR-0018) — so `p1 == p2` and `points.sort()` work
for user types, but no user-defined function ever hides behind an operator symbol.
Math-flavored APIs use UFCS: `v1.plus(v2)`, `p.offset(d).scaled(2.0)`.

**2. Optional argument labels.** Any call may label arguments with the parameter's real
name: `resize(img, width: 300, crop: true)`; labels are never required (except struct
construction, ADR-0017 — now understood as an ordinary call with required labels rather
than a special case). Labeled arguments follow positional ones and may appear in any
order among themselves. A wrong label is a compile error with a did-you-mean. Function
**overloading remains disallowed** (one name = one function per scope; already implied
by ADR-0020's UFCS resolution rule).

> Superseded by [ADR-0037](0037-surface-forks.md) §2. That clause read ADR-0020's UFCS
> rule as forbidding overloading; the rule in fact *resolves* on the first parameter, and
> [spec/05](../spec/05-functions.md) had said so all along. A name now carries as many
> functions as their first parameters distinguish. Nothing else here changes: labels stay
> optional, and two candidates whose first parameters overlap are still an error.

**3. Default parameter values**, restricted to **compile-time-constant expressions**:
`fn connect(host: String, port: Int = 443, timeout: Int = 30)`. Defaults are the pressure
valve that keeps optional knobs from spawning extra function names or `Option`
parameters — overloading distinguishes only the *first* parameter
([ADR-0037](0037-surface-forks.md) §2), so everything after it is defaults and labels.
Defaults compose with labels:
`connect("db.local", timeout: 5)`.

**4. Module-level constants are top-level `let`** — no new keyword. Restricted to
compile-time-evaluable expressions (literals, arithmetic on them, constructors of them);
`pub let` exports; no initialization-order semantics exist because nothing runs.
Convention (a `wzi fmt` warning, not an error): `UPPER_SNAKE_CASE` for top-level lets.

> The declaration and evaluation rule stands. ADR-0074 supersedes only the historical
> casing convention: top-level `let` now uses checked `snake_case`, like every value.
Top-level `var` does not exist — global mutable state stays impossible.

## Rationale
Chosen by the language owner. Monomorphic operators preserve the inference/error
crispness banked by the string-`+` deletion, and Go proves nothing essential is lost;
structural comparison covers the one operator family users genuinely expect on their
types. Optional labels buy Swift-grade call-site readability at zero ceremony where it
isn't wanted. Constant-only defaults avoid the evaluated-at-call-site surprises of
Python's mutable defaults. Top-level `let` reuses existing machinery for the constants
gap.

## Revisit if
Operators: a numeric-computing corpus (vectors/matrices) demonstrating that method
chains genuinely hurt would reopen *arithmetic traits only*, as a superseding ADR.
Labels/defaults: no revisit anticipated. Constants: if compile-time evaluation wants to
grow (user functions in defaults/constants), that becomes the comptime-evaluation
design, a separate ADR.
