# Wizzy v0.1 Spec, 7. Errors, Panics, and `assert`

Decision: [ADR-0004 (try prefix)](../decisions/0004-try-prefix-errors.md).

Wizzy has exactly two failure channels, with a bright line between them:

1. **Recoverable failure** is a *value*: the function returns `Result<T, E>`. Visible in
   the signature, checked by the compiler, handled with `match` or propagated with `try`.
2. **Bugs and impossible states** *panic*: out-of-bounds indexing, numeric overflow,
   division by zero, a Float operation with no real result, a failed `assert`, explicit
   `panic("...")`. Panics abort the
   program with a stack trace. They are **not** catchable in v0.1 and are **not tracked
   as effects**, because a `throw`/`panics` annotation system would end up on nearly every
   function and prove nothing (see [brief-audit.md](../research/brief-audit.md), defect 11).

## `try`

`try expr` unwraps an `Ok`, or **immediately returns the `Err`** from the enclosing
function:

```wzi
fn load_config(path: String) -> Result<Config, ConfigError> {
    let text = try fs.read_text(path)     // on Err: return it now
    let cfg = try parse(text)
    Ok(cfg)
}
```

- `try` is a **prefix operator at the unary level**
  ([ADR-0043](../decisions/0043-try-precedence.md)): it binds tighter than every binary
  operator and looser than every postfix one (`.`, `?.`, `()`, `[]`). Its operand is the
  expression immediately to its right, and that operand must be a `Result`.

  A chain is postfix, so one `try` still covers a whole chain, which is what makes it
  read well:

  ```wzi
  try conn.open().read().parse()      // one mark for the chain
  ```

  And an operator never swallows the mark, so two fallible operations on one line say so:

  ```wzi
  let n = try parse(read_line()) + try parse(peek())
  let m = x + try parse(peek()) + c
  ```

  Parentheses are legal everywhere and required nowhere. `try` appearing more than once
  on a line means the line has more than one failure point, which is the information the
  prefix form exists to show.
- The operand must begin on the **same line** as `try` (a restricted production, since a bare
  `try` at end of line is a parse error, closing the JS-`return` newline hazard).
- `try expr` where `expr: Result<T, E>` has type `T`.
- A function containing `try` must return `Result<_, E2>` where the propagated `E`
  converts to `E2` (in v0.1: `E` and `E2` must be the same type; error-type conversion
  comes with traits in v0.2).
- Scanning the left edge of a function shows every failure point, which is why the prefix
  form won over postfix `?`.

## Handling without propagation

```wzi
match load_config("app.toml") {
    Ok(cfg) => start(cfg)
    Err(e) => {
        print("config problem: {e}")
        return
    }
}
```

Convenience methods on `Result` (prelude): `.unwrap()` (panic on `Err`, for programs
where `Err` is a bug), `.unwrap_or(default)`, `.is_ok()`, `.is_err()`. On `Option`:
`.unwrap()`, `.unwrap_or(default)`, `.map(f)`, `.is_some()`, `.is_none()`.

## When a trap is the wrong answer

A panic is for a bug, so a program that reads its numbers from a file, a socket, or a
user's expression must not reach one on bad input. Every trapping numeric operation has a
`checked_` partner that returns `Option` instead
([chapter 3](03-types.md), [ADR-0090](../decisions/0090-integer-arithmetic-answers-on-request.md)),
and the same pairing runs through the rest of the surface: `xs[i]` traps where `xs.get(i)`
answers, `unwrap` traps where `unwrap_or` answers, and `code_point` traps on text that is
not one character where the caller can count characters first.

One limit has no answering form. **A guest call stack deeper than 4,000 frames panics with
`call depth limit reached`**, on every backend, and no `checked_` form exists because the
failure belongs to the call rather than to a value. A recursive-descent parser reading
untrusted text therefore counts its own nesting and refuses deep input before the runtime
does. The limit is fixed, not a tuning knob. The panic is still a structured exit: a call
that reached admission owns its transferred arguments, closes them without running its
body, and then unwinds its callers. Compiler-invoked cleanup remains admissible at the
limit, so reaching the limit cannot disable `close`.

## `panic` and `assert`

```wzi
panic("unreachable: validated above")

assert xs.len() > 0
assert total == 100, "percentages must sum to 100, got {total}"
```

- `panic(message)`: a prelude function that never returns.
- `assert cond` / `assert cond, message`: a builtin statement that panics when `cond` is
  false. Usable **anywhere**, not just tests; it is always evaluated (no release-mode
  stripping in v0.1, predictability first).

A failed `assert` with no message of its own, on a **comparison**, says what the two
sides were: `assert total == 100` on a total of 97 panics with

```text
assertion failed: 97 == 100
```

The caret already says which `assert` failed, so the values are the part a reader does
not otherwise have, and it is the most-read message in a test suite. Both sides are
evaluated exactly once, left then right, which is what comparing them did anyway, and
each is rendered the way interpolation renders it, so a value looks the same wherever it
is shown. A condition that is not a comparison has no two sides to name and panics with
`assertion failed`; a written message replaces all of this and is used as given.
