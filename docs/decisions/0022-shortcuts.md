# ADR-0022: Shortcuts — `??` and `?.`; Tuple Assignment; No `++`; `List` Confirmed

- Status: accepted
- Date: 2026-08-23

## Problem
The language owner asked which "powerfully simple" shortcuts Wizzy should adopt
(prompted by `++`), and whether `List` is the right name for the one sequence type given
the vector-vs-array terminology mess.

## Decisions

**1. No `++`/`--`.** Considered with full context (C's expression-form footguns; Go's
safe statement-only middle; Swift's removal rationale) and the owner chose removal:
`x += 1` is one character longer and unambiguous. The tokens `++` and `--` are reserved
solely to power a diagnostic pointing at `+= 1`.

**2. `??` (or-else) and `?.` (optional chaining) are adopted.** The `?` character was
free precisely because ADR-0004 chose prefix `try` over postfix `?` — the decisions
compose. Semantics:

- `a ?? b` — `a: Option<T>`, `b: T`, result `T`; `b` is evaluated only if `a` is `None`
  (short-circuit). Exactly `.unwrap_or(...)` with laziness.
- `expr?.field`, `expr?.f(args)` — `expr: Option<T>`; `None` short-circuits the whole
  chain to `None`, `Some(v)` proceeds (UFCS applies, so `user?.display_name()` works).
  A chain's type is `Option` of the final result.
- `??` sits low in precedence (just above assignment, below `||`); `?.` binds like `.`.

**3. Tuple destructuring on assignment.** `(a, b) = (b, a)` — the pattern `let` already
supports, extended to assignment targets that are existing `var`s (or inout params).
The right side is evaluated fully first, then targets are assigned left-to-right. Swap
without a temp; multi-return into existing variables.

**4. `List<T>` keeps its name, and stays the only sequence type.** Terminology recorded:
a classic *array* is fixed-length (size in the type — type-level numbers); a *vector*
is a growable array (length + capacity + realloc). Wizzy's `List` is a vector. A
fixed-size array type is deferred to the native/FFI milestone as an optimization
concern, never a second everyday concept; if it lands, the name `Array` remains free
for it.

## Rationale
Chosen by the language owner. `??`/`?.` are the highest-frequency ergonomic win
available — map indexing and `.get` already return `Option`, so or-else appears in
nearly every program — at the cost of two operators with Swift/Kotlin/C#-proven
semantics. `++` failed the same test string-`+` failed: a second spelling for an
existing one-liner, with historic footguns. Tuple assignment reuses existing pattern
machinery. `List` reads as plain English and leaves `Array` available for a true
fixed-size type later.

## Revisit if
No revisits anticipated. `?.` on `Result` (error chaining) is deliberately excluded —
`try` owns that lane; corpus evidence of `Result`-chaining pain would reopen it as a
separate ADR.

**Amended 2026-12-22 (item 4).** The native milestone came and went without a fixed-size array, and nothing
measured there asked for one. The type is deferred from active scope and sits in the
[roadmap's deferred list](../../ROADMAP.md#roadmap-subtraction) with no milestone. The name `Array` stays free
for it.
