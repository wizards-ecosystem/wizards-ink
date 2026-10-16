# Wizzy v0.1 Spec, 7. Errors, Panics, and `assert`

Decision: [ADR-0004 (try prefix)](../decisions/0004-try-prefix-errors.md).

Wizzy has exactly two guest failure channels, with a bright line between them:

1. **Recoverable failure** is a *value*: the function returns `Result<T, E>`. Visible in
   the signature, checked by the compiler, handled with `match` or propagated with `try`.
2. **Bugs and impossible states** *panic*: out-of-bounds indexing, numeric overflow,
   division by zero, a Float operation with no real result, a failed `assert`, explicit
   `panic("...")`. Panics abort the
   program with a stack trace. They are **not** catchable in v0.1 and are **not tracked
   as effects**, because a `throw`/`panics` annotation system would end up on nearly every
   function and prove nothing (see [brief-audit.md](../research/archive/brief-audit.md), defect 11).

Host execution can also stop through cancellation, termination or the accepted FD-08
resource-limit contract below. Those outcomes use structured unwind; they add no guest
catch or `Result` construct.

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
  converts to `E2` (`try-needs-result` otherwise). When `E` is `E2`, `try` returns the
  `Err` unchanged. When they differ, `E` converts through its one conformance to the
  prelude's `ConvertsTo<E2>` ([chapter 10](10-traits.md#what-interfaces-do-not-have)):
  on `Err` only, `try` moves the error into that conformance's `convert` and returns
  `Err` of the result, so the error transfers exactly once and an `Ok` never reaches the
  conversion. A type parameter `E` converts through its own `ConvertsTo<E2>` bound. No
  conformance is `missing-conversion`, naming both types; two that apply are
  `ambiguous-conversion`, naming both
  ([ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md),
  [ADR-0158](../decisions/0158-a-local-interface-argument-owns-its-conformance.md)).
  There is no built-in list of convertible errors.

  ```wzi
  enum AppError {
      Usage(String)
  }

  conform ParseError to ConvertsTo<AppError> {
      fn convert(error: ParseError) -> AppError {
          AppError.Usage("a count must be a whole number")
      }
  }

  fn count(text: String) -> Result<Int, AppError> {
      Ok(try text.parse_int())
  }
  ```

  An error type that nothing has settled where `try` is written is taken to be `E2`.
  `convert` admits no authority, and a panic or a cancellation inside it is an ordinary
  abnormal exit: the conversion's frame cleans up the error it owns, and
  the frame `try` was leaving cleans up its own.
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

## Guest call-depth budget

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) replaces the
fixed 4,000-call panic with a declared execution budget. The
[G-027 runtime record](../research/guest-depth-runtime-2026-09-05.md) is its
implementation evidence, and [STATUS.md](../../STATUS.md) states what holds today. This
chapter states the contract and declares no gate.

An execution declares one immutable maximum of simultaneous logical guest calls **per
task**, default **65,536**. Implementations must support explicit configurations from 0
through 65,536 inclusive; that is the portable supported minimum, not a minimum allowance
imposed on a host. A host may choose a smaller value, including zero. Larger `u32` limits
may be supported; invalid or unsupported configurations are refused before execution,
never silently clamped. Default entrypoints select exactly 65,536. There is no implicit
unlimited setting, environment override or backend-dependent default.

Each task starts with depth zero and owns non-clonable permits for admitted semantic
calls. `main`, each separately selected test, a standalone host function entry and each
spawn thunk charge one root call. Named calls, UFCS, function values and closures charge
one call after normal operand/default evaluation and argument ownership transfer, before
any body instruction. At current depth `d`, admission succeeds exactly when `d < limit`;
otherwise attempted depth is `u64(d) + 1`. A refused call owns its transferred arguments
for cleanup but owns no admitted permit. It executes no body and performs no `inout`
copy-out. Successful permits retire once, after cleanup and the existing return/writeback
transition; refused-owner retirement does not decrement depth.

Blocks, loops/back-edges, primitives, constructors, and synthetic default/constant
evaluation do not charge guest calls. The existing restrictions on calls inside defaults
and constants stand. Native inlining and guarded constant-return summaries preserve each
semantic call's admission, even when computation or a machine frame is elided. Yield,
park, resume and native/VM transfer preserve the same live permits without recharging.

A child inherits the immutable limit and starts its own count; parent occupancy and
inherited spawn traces are diagnostic ancestry, not child depth. Reserve the child's root
permit atomically with registration before publishing the runnable task. Cancellation
before start releases it once. Join and scope do not themselves charge depth; parked
parents retain their permits. Reusing a task slot starts fresh state. No aggregate task
quota is added: depth does not bound total live frames, task creation, memory or steps.
REPL entries charge one active root each; saved locals alone retain no permit between
entries, and a failed call cannot be resumed.

At zero, exempt cleanup of arguments transferred into a refused host entry can still
attempt spawn. The prepared child's root then fails at attempted depth one before
scope/runnable publication. Its cause names the prepared child, spawn site and thunk;
its pending capture/entry owner uses refused-call cleanup with no counted permit.
That cause propagates into the spawning cleanup with existing primary/suppression
rules. Neither refused entry body runs.

**Implicit compiler-invoked `close` entry is always admissible and exempt:** it neither
increments nor decrements depth. Explicit guest `close` and ordinary helpers called
inside any close use normal admission. Cleanup has no fresh or raised allowance; guest
permits stay occupied until their frames retire. Thus implicit close can enter at
saturation while a helper fails. With one ordinary slot left, the helper can use it,
because the implicit entry consumes none. This deliberately changes the old diagnostic
entry-based helper count. Remaining cleanup still runs through the one shielded unwind
with primary/suppressed causes. Guaranteed entry and ownership processing do not promise
successful arbitrary cleanup work, termination or a hidden time allowance.

Admission and entry fuel form one boundary after ownership transfer. A pending
cancellation or scope failure at an existing checkpoint before transfer is delivered
first. Once transfer occurs, decide admission and account entry fuel before any new body
instruction or yield. A refused call starts resource-limit unwind; an admitted call whose
entry exhausts fuel yields at its body continuation with its permit retained. Later
signals follow ordinary cleanup shielding and first-primary suppression rules.

Exhaustion is FD-08, a typed **host execution outcome** in the existing abnormal signal
carrier. It is distinct from panic, cancellation, termination and `Result.Err`; it adds
no catchable guest failure channel or `checked_call`. The payload is:

```text
ResourceLimit {
    budget: "guest-call-depth",
    limit: u32,
    attempted: u64,
    task: logical task identity,
    site: source site or explicit unavailable host-entry site,
    callee: logical callable identity
}
```

The host discriminant is `resource-limit`. The exact human first line is
`resource limit reached: guest-call-depth (limit L, attempted A)`. Stack/spawn provenance
and typed suppressed causes retain their own kinds and sites. Host/JSON results expose
the typed cause from that carrier; existing failure strings may remain projections, not
the source clients parse to recover its type. Existing non-budget rendering stands.

A root resource limit gives status 1 and `driver.finish()` still runs once. An already
primary nonzero termination keeps its status; termination zero plus a non-cancellation
cleanup failure becomes 1, including a suppressed resource-limit cause. A child limit
cancels siblings and propagates the first failure after scope quiescence. This does not
implement future supervision. Different legal schedules can encounter different first
failures. Deterministic-scope equality concerns successful runs with equal declared limits.

Record the limit in simulation/replay identity and explicitly refuse a changed-limit
replay. A host may explicitly start a fresh execution with another limit, reusing compiled
source but never failed frames, partial tasks or consumed resources. There is no automatic
retry. A contextual resource limit is not cached as a constant panic or value. Checked
depth arithmetic cannot wrap; host allocation failure remains FD-07.

The accepted host field is `max_call_depth: u32`; explicit run/test/native entrypoints
carry it. The accepted CLI option is `--max-call-depth N` on guest execution commands
(run, test, simulation/replay and REPL), parsed as nonnegative decimal `u32`. It does not
apply to check, format or compile. The implementation exposes the profile through
host entrypoints and `--max-call-depth` on current run/test/REPL commands. Simulation/replay
uses the host API; this does not introduce new CLI commands.
Detached `wizrt` keeps its existing image format and other execution budgets; its depth
payload aligns to this contract with body/PC attribution where source is absent. Its
existing `usize` setter need not narrow.

The 65,536 configuration is not evidence that every arbitrary body fits at that depth.
Allocation, register and output limits retain their own meanings. Independent small-budget
fixtures and abstract-owner accounting are required, and actual supported-backend deep
execution requires separate reviewed evidence. No larger host stack is a correctness
mechanism; native calls preserve ownership and exact continuation through the guest-call
trampoline specified in ADR-0137.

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
