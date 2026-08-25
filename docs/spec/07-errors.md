# Wizzy v0.1 Spec — 7. Errors, Panics, and `assert`

Decision: [ADR-0004 (try prefix)](../decisions/0004-try-prefix-errors.md).

Wizzy has exactly two failure channels, with a bright line between them:

1. **Recoverable failure** is a *value*: the function returns `Result<T, E>`. Visible in
   the signature, checked by the compiler, handled with `match` or propagated with `try`.
2. **Bugs and impossible states** *panic*: out-of-bounds indexing, `Int` overflow,
   division by zero, a failed `assert`, explicit `panic("...")`. Panics abort the
   program with a stack trace. They are **not** catchable in v0.1 and are **not tracked
   as effects** — a `throw`/`panics` annotation system would end up on nearly every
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

- One `try` covers its **entire operand expression** (Swift scoping), and what it
  unwraps is that whole operand — which must therefore be a `Result` itself. This is
  what makes a chain read well: `try conn.open().read().parse()` marks the chain once,
  so "try try try" within one line never occurs.

  It also means a `try` takes more than it looks like it takes. The operand runs to the
  end of the expression, past operators that bind more tightly than the one the `try` is
  an operand of:

  ```wzi
  try parse(a) + parse(b)      // is try (parse(a) + parse(b))
  x + try parse(b) + c         // is x + try (parse(b) + c)
  ```

  No operator in Wizzy produces a `Result` — `+` is numeric, comparisons are `Bool` —
  so an operator handed one is always this rule, and the compiler says so:
  `error[try-scope]`. The parentheses say which part was meant:

  ```wzi
  let n = (try parse(read_line())) + (try parse(peek()))
  let m = add(try parse(read_line()), try parse(peek()))
  ```

  A `try` with nothing after it needs no parentheses, so an argument and a whole
  right-hand side are ordinary. **The rule worth remembering is that a `try` which is
  not the leftmost thing in its expression is parenthesised.**

  > **Open.** Whether one `try` should instead *distribute* over every fallible
  > subexpression — making `try parse(a) + parse(b)` legal — is undecided. It turns
  > `try` from an operator into a scope, and a scope has to say what happens to a
  > `Result` that was *meant* as a value inside it. Found by the generated corpus
  > ([ADR-0041](../decisions/0041-evidence-source.md)); recorded here rather than decided
  > in passing.
- The operand must begin on the **same line** as `try` (restricted production — a bare
  `try` at end of line is a parse error, closing the JS-`return` newline hazard).
- `try expr` where `expr: Result<T, E>` has type `T`.
- A function containing `try` must return `Result<_, E2>` where the propagated `E`
  converts to `E2` (in v0.1: `E` and `E2` must be the same type; error-type conversion
  comes with traits in v0.2).
- Scanning the left edge of a function shows every failure point — that's why the prefix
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

Convenience methods on `Result` (prelude): `.unwrap()` (panic on `Err` — for programs
where `Err` is a bug), `.unwrap_or(default)`, `.is_ok()`, `.is_err()`. On `Option`:
`.unwrap()`, `.unwrap_or(default)`, `.map(f)`, `.is_some()`, `.is_none()`.

## `panic` and `assert`

```wzi
panic("unreachable: validated above")

assert xs.len() > 0
assert total == 100, "percentages must sum to 100, got {total}"
```

- `panic(message)` — prelude function, never returns.
- `assert cond` / `assert cond, message` — builtin statement, panics when `cond` is
  false. Usable **anywhere**, not just tests; it is always evaluated (no release-mode
  stripping in v0.1 — predictability first).

A failed `assert` with no message of its own, on a **comparison**, says what the two
sides were: `assert total == 100` on a total of 97 panics with

```text
assertion failed: 97 == 100
```

The caret already says which `assert` failed, so the values are the part a reader does
not otherwise have — and it is the most-read message in a test suite. Both sides are
evaluated exactly once, left then right, which is what comparing them did anyway, and
each is rendered the way interpolation renders it, so a value looks the same wherever it
is shown. A condition that is not a comparison has no two sides to name and panics with
`assertion failed`; a written message replaces all of this and is used as given.
