# Wizzy v0.1 Spec, 7. Errors, Panics, and `assert`

This chapter covers `Result` and `try`, panics and `assert`, and execution budgets.

Decision: [ADR-0004 (try prefix)](../decisions/0004-try-prefix-errors.md).

The running Wizzy program is the *guest*, and the toolchain or embedding that runs it is the
*host*. Wizzy has exactly two guest failure channels, with a bright line between them:

1. **Recoverable failure** is a *value*: the function returns `Result<T, E>`. Visible in
   the signature, checked by the compiler, handled with `match` or propagated with `try`.
2. **Bugs and impossible states** *panic*: out-of-bounds indexing, numeric overflow,
   division by zero, a Float operation with no real result, a failed `assert`, explicit
   `panic("...")`. A panic unwinds its task, running cleanup on the way out
   ([chapter 12](12-resources.md#every-exit-cleans-up)), and a child's panic cancels its
   siblings and propagates from its `scope`
   ([chapter 11](11-concurrency.md#failure-and-cancellation)). When the panic reaches the
   root, the program ends with a stack trace and process code 1
   ([ADR-0083](../decisions/0083-one-runtime-driver.md)); a cleanup panic during an `exit`
   request with a nonzero code keeps that code instead
   ([FD-05 and FD-09](../design/interactions.md)). Ordinary code cannot catch a panic:
   the one construct that draws a fault domain smaller than the process is
   [`supervise`](#supervised-domains), and what it receives is a `Fault` value, not the
   failed stack. Panics are **not tracked as effects**, because a `throw`/`panics`
   annotation system would end up on nearly every function and prove nothing (see
   [brief-audit.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/brief-audit.md), defect 11).

Host execution can also stop through cancellation, termination or the resource limits
below, row FD-08 of the [fault-domain table](../design/interactions.md). Those outcomes
use structured unwind; they add no guest catch or `Result` construct. A `supervise`
expression can receive a panic or a resource limit as a `Fault`
([Supervised domains](#supervised-domains)); cancellation and termination stay unconvertible.

## `try`

`try expr` unwraps an `Ok`, or **immediately returns the `Err`** from the enclosing
function:

```wzi
fn load_config(path: String) -> Result<Config, ConfigError> uses fs.read {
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
`.unwrap()`, `.map(f)`, `.is_some()`, `.is_none()`; `x ?? default` gives the default lazily.

## When a panic is the wrong answer

A panic is for a bug, so a program that reads its numbers from a file, a socket, or a
user's expression must not reach one on bad input. Every panicking numeric operation has a
`checked_` partner that returns `Option` instead
([chapter 3](03-types.md), [ADR-0090](../decisions/0090-integer-arithmetic-answers-on-request.md)),
and the same pairing runs through the rest of the surface: `xs[i]` panics where `xs.get(i)`
answers, `unwrap` panics where `??` answers, and `code_point` panics on text that is
not one character where the caller can count characters first.

## Guest call-depth budget

Guest calls are bounded by a declared execution budget
([ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)). This section
states the contract. The [runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is
its implementation evidence, and [STATUS.md](../../STATUS.md) states what holds today.

An execution declares one immutable maximum of simultaneous logical guest calls **per
task**, default **65,536**. Implementations must support explicit configurations from 0
through 65,536 inclusive; that is the portable supported minimum, not a minimum allowance
imposed on a host. A host may choose a smaller value, including zero. Larger `u32` limits
may be supported; invalid or unsupported configurations are refused before execution,
never silently clamped. Default entrypoints select exactly 65,536. There is no implicit
unlimited setting, environment override or backend-dependent default.

Each task starts with depth zero and owns non-clonable permits for admitted semantic
calls. `main`, each separately selected test, a standalone host function entry and each
spawn thunk, the compiler-built function a new task enters to evaluate its `spawn`
expression, charge one root call. Named calls, UFCS, function values and closures charge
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

The host field is `max_call_depth: u32`. On `wzi run`, `wzi test` and `wzi repl`,
`--max-call-depth N` takes a nonnegative decimal `u32`. The limit applies to guest execution.
Detached `wizrt` keeps its image format and its other execution budgets. Its depth
payload uses body and PC attribution where source is absent.

A program can run out of memory before reaching its depth limit. Each native task
has its own stack and preserves its call owners and continuation across suspension
([ADR-0236](../decisions/0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md)).

## Guest memory budget

All tasks in an execution share one immutable limit on live guest bytes
([ADR-0228](../decisions/0228-every-register-has-a-type-at-every-instruction.md)).
The host field `max_memory: u64` and the decimal option `--max-memory N` on
`wzi run`, `wzi test` and `wzi repl` accept 0 through 2,147,483,648 bytes.
The default is 2 GiB. The host rejects larger values before execution. Each
selected test starts a new account. Saved REPL values keep their charges
between entries.

The engine charges guest objects at their layout size, buffers at capacity,
task stacks and register frames, and each spawned task's scheduler record and inherited
call trace while live. A scope's retained entry for each child is charged until
it is removed or the scope ends. Shared storage costs its bytes once.
Suspension retains the charges. Releasing storage returns its bytes to the same
account. An implicit `close` can enter at the limit. Allocations in its body
and calls to ordinary helpers still need room.

The limit leaves out:

- the frames of implicit closes;
- values with no fields;
- fixed scope headers;
- native libraries, components and the compiler.

Implicit closes can nest: a `close` that creates a resource and drops it runs that resource's
`close` inside its own cleanup. When every such `close` does the same, the program does not
terminate by itself, and neither the call depth nor the memory limit counts what it does. Each
engine still bounds a nest that stays in one task. The VM counts the frames of implicit closes apart and
refuses one that would take them past the limit plus 64 KiB, with the `guest-memory` failure.
Native code keeps them on the task's reserved stack. A `close` that finds no room there raises a
failure, as a host allocation does (FD-07), and runs once enough of the stack has unwound. A nest
of closes may do so once for each 32 KiB of the limit plus 64 KiB. The next `close` is refused with
the `guest-memory` failure, which the report lists below the first. The reserved stack is used again
each time, so this bounds how long the nest runs. On both engines a refused `close` has not started,
so its argument is cleaned field by field ([chapter 12](12-resources.md)). The release of a file,
pipe, child process, listener or socket runs no Wizzy code and is never refused.

A nest whose `close` spawns a task for the next one, like any program that spawns tasks without end, is
charged for each task's handle, stack, register frames, scheduler record, inherited call trace and
retained scope entry. The engine refuses a spawn that would pass the limit with `guest-memory`
before publishing its child. The VM's reservation covers a possible private copy of the inherited
trace; the native reservation covers the caller sites kept with the child. The engines charge their
own layouts, so a limit can refuse the same program at different spawns.

If a reservation would exceed the limit, the engine refuses it and leaves
the live count unchanged. The `guest-memory` failure reports the attempted
live total in bytes. The VM and native engine use different representations,
so a given program can require different byte counts. The limit covers guest
storage only. Host allocation failure remains FD-07.

## Execution budget failures

Exhaustion is a typed **host execution outcome** in the existing abnormal signal carrier,
row FD-08 of the [fault-domain table](../design/interactions.md). It is distinct from
panic, cancellation, termination and `Result.Err`; it adds no catchable guest failure
channel or `checked_call`: a [`supervise`](#supervised-domains) outside the failing task
receives it as a `Fault`, and the failing call never gets a value. The payload is:

```text
ResourceLimit {
    budget: "guest-call-depth" | "guest-memory" | "component-fuel",
    limit: u64,
    attempted: u64,
    task: logical task identity,
    site: source site or explicit unavailable host-entry site,
    callee: logical callable identity
}
```

The host discriminant is `resource-limit`. The exact human first line is
`resource limit reached: <budget> (limit L, attempted A)`. A component call's fuel is the
`component-fuel` budget ([chapter 15](15-foreign-boundaries.md#instantiating-a-component)), a constant of the
toolchain whose callee is the component and whose site is the call. Stack/spawn provenance
and typed suppressed causes retain their own kinds and sites. Host/JSON results expose
the typed cause from that carrier; existing failure strings may remain projections, not
the source clients parse to recover its type. Existing non-budget rendering stands.

A root resource limit gives status 1 and `driver.finish()` still runs once. An already
primary nonzero termination keeps its status; termination zero plus a non-cancellation
cleanup failure becomes 1, including a suppressed resource-limit cause. A child limit
cancels siblings and propagates the first failure after scope quiescence to the scope's
owner, where a [`supervise`](#supervised-domains) around the child receives it as
`FaultKind.ResourceLimit`. Different legal schedules can encounter different first
failures.

Simulation and replay take their limits through the host API. Simulation records
both the depth and memory limits. Replay refuses a change to either before
execution. A host may start a fresh execution with other limits, reusing compiled
source but never failed frames, partial tasks or consumed resources. There is no automatic
retry. A contextual resource limit is not cached as a constant panic or value. Checked
depth arithmetic cannot wrap; host allocation failure remains its own outcome, row FD-07.

## Supervised domains

A panic or a resource limit ends a fault domain, and by default the domain is the process.
`supervise` is the one construct that draws a smaller one
([ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md),
[ADR-0198](../decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md)):

```wzi
fn handle(req: Request) -> Response {
    match supervise restart(limit: 2) { route(req) } {
        Ok(response) => response
        Err(fault) => http.internal_error(fault.summary())
    }
}
```

`supervise [policy] { body }` evaluates to `Result<T, Fault>`, where `T` is the type of the
body and must be `Transfer`. The grammar is that of `while`: an optional policy
expression, then a block. The body runs as the single child task of a fault domain, so it
crosses the way a `spawn`ed expression does ([chapter 11](11-concurrency.md#supervised-domains)):
a `Copy` capture is copied, a `Transfer` capture is moved, and the body has a fresh
guest-call count. A deep recursion in the body spends the body's budget, not the caller's.

When the body returns, the value is `Ok(value)`. When it panics or reaches a
resource limit, the body's stack is unwound and never resumed, every owner it held is closed in
reverse order in the one shielded unwind, and the value is `Err(fault)` once the domain is
quiet. Cleanup failures during that unwind are suppressed on the fault. The code that
holds the `Fault` is the supervisor, outside the failed stack; it cannot catch or resume
anything inside it.

`supervise` contains a panic and a resource limit, and a component trap. It does not contain cancellation, process termination, a deadlock, a capability
denial or a native crash. Cancellation delivered to the supervisor reaches the body as it
reaches a sibling, and the expression yields no value. A supervisor that unwinds for any reason
before it takes a fault its domain already holds drops that fault, with every `close` panic
suppressed on it, and nothing reports it. A failure that had not reached the domain was never
contained and is reported, as in any cancelled task
([chapter 11](11-concurrency.md#failure-and-cancellation)): a `close` that panics while the
cancelled body unwinds, or a panic a `scope` inside the body had recorded and not yet raised. `supervise` is not an effect, and
the body's effects count against the enclosing function as a `scope` body's do.

### Policy

With no policy the body runs once and a failure is returned. The one policy is
`restart(limit: n)`, a call that yields an opaque prelude `Restart` value; `restart` is an
ordinary function, and a limit below 0 or above 4294967295 panics. The body then runs again as a fresh child
task, up to `n` more times, entering from its start with fresh copies of the values it
captured. After `n` restarts the last incarnation's fault is returned with `restarts()`
equal to `n`. A restarted body cannot capture a linear value, since a moved capture does
not survive the first run:

```text
error[restart-needs-copy-captures]: a restarted body runs again, so it cannot take a linear value
```

A restart never replays an effect the earlier incarnation performed. There is no clock,
window or backoff: a program that needs one waits for the clock capability. One-for-one and
one-for-all are not policies. One `supervise` around a `scope` of spawns is one-for-all,
because the scope already cancels the siblings; one `supervise` per child is one-for-one.
Supervisors nest as ordinary expressions, and the inner one reports to the outer under its
own policy.

### `Fault`

`Fault` is a compiler-owned opaque `Data` type, so it may be sent between tasks, returned
from a `spawn` or an outer `supervise`, and carried through a `Channel<Fault>`. It is `Copy`
and `Transfer` and has no `Show`, `Eq`, `Ord` or `Hash`. Its methods are built in.

| Method | Answers |
| --- | --- |
| `kind()` | `FaultKind.Panic`, `FaultKind.ResourceLimit` or `FaultKind.ComponentTrap` |
| `message()` | the panic message, or the resource-limit text |
| `summary()` | one line: `panic: ...` or the resource-limit text |
| `report()` | the multi-line text the root prints for the same failure: location, stack, suppressed causes |
| `site()` | `path:line:column` of the failure |
| `restarts()` | how many times the body was started again |
| `suppressed()` | the cleanup failures suppressed on it, as `List<Fault>` |
| `propagate()` | `Never`: raises the retained failure again, with the `supervise` site added to its stack |

`message()`, `summary()`, `report()` and `site()` redact secret text: where a panic's text holds
one that was wrapped into a `Secret` or exposed from one, they show `<redacted>`
([chapter 13](13-effects.md#secrets)).

To convert, match: `Err(fault) => Err(AppError.Internal(fault.summary()))`. To make
`try` read, conform `Fault` to `ConvertsTo`, and `try supervise { ... }` converts on its own.
To stop, return. To propagate, call `fault.propagate()`.

```wzi
conform Fault to ConvertsTo<AppError> {
    fn convert(error: Fault) -> AppError {
        AppError.Internal(error.summary())
    }
}

fn handle(n: Int) -> Result<Int, AppError> {
    let value = try supervise { risky(n) }
    Ok(value + 1)
}
```

The body is a closure, so `return` and `try` inside it leave the body and not the enclosing
function: `return 10` makes the body's value `10`, and a failing `try` makes it the `Err`,
so `supervise { try parse(n) }` is an `Ok` of that `Result`. The trace's `supervised` events
carry the failed incarnation number and the restart count.

`supervise` runs on the bytecode VM and as native code.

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

## How a failure is shown

A failure that ends the program is written to standard error after whatever the program wrote
there, in this shape:

```text
panic: inside the window
  --> main.wzi:20:5
  in fail_after at main.wzi:32:5
  in main at main.wzi:23:1
suppressed panic: close of bad fails
  --> main.wzi:12:9
```

- The first line is `panic: ` and the message, or, for an execution budget, the
  `resource limit reached: ...` line above.
- `  --> ` gives the site that failed as `path:line:column`, the column counted in characters
  from 1, and the path as the program's own, relative to its project.
- Then one `  in NAME at SITE` line per active call, innermost first: `NAME` is the function,
  `fn(..)` for a closure, and `close` for a cleanup the compiler called; `SITE` is where that
  call was made, or, for `main`, the declaration. A `close` line names the block whose cleanup
  called it when that block ended normally: a function's body for its parameters, a `match` arm's
  for what its pattern bound, the `scope` for a result nobody joined. A `return`, `break`, `continue`
  or `try` that leaves blocks is itself named, for everything it closes. A value left queued in a
  channel whose last handle goes before a block ends names the operation that released it: an
  assignment, or its target when it destructures, a call, or the other expression that used the
  temporary. When a failure or a
  cancellation unwinds the block, the line names the operation the unwind left in that frame: the
  one that failed or was cancelled in the innermost frame, the call in an outer one. A task
  cancelled between two turns of a loop left the loop, and a frame that had run nothing, as in a
  task cancelled before it started or a call past the depth limit, left its body: the function's
  declaration, or the spawned expression. A spawned task's lines continue the lines its spawner
  had at the `spawn`, and the thunk a `spawn` or `supervise` body enters has no line of its own; `propagate()` adds `in supervise at SITE`,
  the `supervise` expression, innermost. A stack deeper than seventeen calls shows its eight innermost and eight outermost lines with
  `  ... N more frames ...` between.
- Each cause suppressed on the primary follows, in the order it was suppressed, each
  followed by the causes suppressed on it: `suppressed panic: MESSAGE` or `suppressed
  resource limit reached: ...`, then its own `  --> ` line.
- A blank line ends the report. A program that ends with `exit(n)` shows nothing unless a
  failure was suppressed on the exit, when each suppressed cause shows as above and a
  suppressed exit as `suppressed exit(n)` with its site. `main` returning `Err(e)` writes `e`
  as `{e}` would show it with [secret text redacted](13-effects.md#secrets), then a newline.
