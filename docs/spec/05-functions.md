# Wizzy v0.1 Spec, 5. Functions

This chapter defines function declarations, argument labels and defaults, uniform call
syntax, `inout` and `read` parameters, closures, effect clauses, and the entry point.

## Declaration

```wzi
fn distance(a: Point, b: Point) -> Float {
    let dx = b.x - a.x
    let dy = b.y - a.y
    sqrt(dx * dx + dy * dy)
}
```

- Parameter types are always written (inference is local to bodies, not signatures,
  signatures are contracts, for humans and tools alike).
- A parameter binder is an irrefutable name, `_`, tuple, or struct pattern, recursively
  ([ADR-0046](../decisions/0046-binders-are-patterns.md)). Literals, ranges, or-patterns,
  and variants are `refutable-binder`. `inout` and `read` remain plain names because
  a borrowed parameter keeps one place for its caller.
- `-> Type` is omitted for unit-returning functions.
- A named function is declared at module scope. `fn name(...)` inside a body is
  `local-named-function`; a local function value is a closure bound by
  `let name = fn(...) { ... }`. The refused declaration still checks its signature and
  body, and its name stays in scope as a mark, so later uses of it are not reported again.
- Parameters are immutable inside the body unless declared `inout`
  ([chapter 2](02-bindings-and-mutation.md)).
- One name carries as many functions as can be told apart by what they take *first*,
  never two whose first parameters could be the same value
  ([ADR-0037](../decisions/0037-surface-forks.md) §2, spelled out below). Everything
  after the first parameter is settled by defaults and labels rather than by more
  functions ([ADR-0020](../decisions/0020-simplicity-triple.md)).

## Argument labels and defaults

A plain-name parameter may be **labeled** with that name, at the caller's choice, never
required ([ADR-0021](../decisions/0021-calls-and-constants.md)). Wildcard, tuple, and
struct parameter patterns are positional-only; the language never invents a label from a
pattern ([ADR-0072](../decisions/0072-parameter-patterns-without-names-are-positional.md)):

```wzi
resize(img, width: 300, height: 500, crop: true)   // labels where they help
max(a, b)                                          // none where they don't
```

Labeled arguments follow the positional ones and may appear in any order among
themselves. A wrong label is a compile error with a did-you-mean. Struct construction
([ADR-0017](../decisions/0017-call-syntax-constructors.md)) is simply a call where
labels are required.

Labels and defaults are part of a direct resolved declaration's call interface, not of a
structural `fn(...) -> T` type
([ADR-0079](../decisions/0079-one-explicit-type-application.md)). A call through a function
value is positional and exact-arity. Storing a named function or constructor therefore
does not hide labels, defaults, or shorthand in two values with the same function type.

A generic call may supply every type argument explicitly as
`callee<T1, ..., Tn>(arguments...)`. It supplies all or none, and the following call is
required; Wizzy has no partially specialized function value. An empty `<>` is
`type-arity`.

Parameters may carry **default values**, restricted to compile-time-constant
expressions. This includes tuple and struct parameter patterns; their default supplies the
whole positional value before the binder destructures it:

```wzi no-parse
fn read_config(path: String, retries: Int = 3, limit: Int = 30) -> Result<Config, Error>
    uses fs.read
{ ... }

try read_config("app.conf")               // both defaults
try read_config("app.conf", limit: 5)     // skip the middle one by label
```

## Uniform function call syntax: there are no methods

`a.f(b)` is uniform call syntax ([ADR-0020](../decisions/0020-simplicity-triple.md)), with
one additional value case from [ADR-0049](../decisions/0049-callable-fields.md). The
spelling has a field interpretation when `f` is a function-valued field of `a` that accepts
the written arguments, and a UFCS interpretation when an **in-scope function accepts the
receiver first and the written arguments after it**. Exactly one viable interpretation is
called; both viable is `ambiguous-call`; neither uses the ordinary field/call diagnostics.
There is no method declaration or `impl` block; what look like
methods on built-in types (`xs.len()`, `s.trim()`) are ordinary prelude functions, and
your own functions chain the same way:

```wzi no-parse
fn scaled(s: Shape, k: Float) -> Shape { ... }
fn area(s: Shape) -> Float { ... }

let a = shape.scaled(2.0).area()      // identical to
let b = area(scaled(shape, 2.0))      // this: pick what reads better
```

Rules:

- Resolution is type-directed: after `x.`, exactly the in-scope functions accepting
  `x`'s type as first parameter are candidates (that is also what autocomplete shows).
  **In scope** means this module's functions, and the `pub` functions of the module that
  declares `x`'s type, its **home module**
  ([ADR-0092](../decisions/0092-dot-calls-reach-the-type-s-home-module.md)). A function
  written beside the type it takes is therefore callable on that type from anywhere, and
  the prelude is every value's fallback because the prelude declares `List`, `Map`,
  `String` and the rest. A nominal `struct` or `enum` has one home module; a type
  parameter, a tuple and a function type have none, so they see this module and the
  prelude only. A local function and a home-module or prelude function that both accept
  the call make it `ambiguous-call`. Overlapping functions inside one module are refused
  where they are declared. A qualified spelling such as `geometry.area(x)` names the
  desired module when two functions compete.

  Fallback is decided per call, not per name
  ([ADR-0120](../decisions/0120-shadowing-yields-a-call-it-cannot-take.md)). The nearest
  group holding a candidate that accepts the receiver is tried first. If it cannot
  accept the written arguments, a single viable candidate in a farther group is the
  call. If both groups can accept them, the call is ambiguous. So a wrapper may take
  its own name from the prelude and still reach past itself:

  ```wzi
  fn get(xs: List<Int>, i: Int, fallback: Int) -> Int {
      match xs.get(i) {          // the prelude's `get`, not this one
          Some(v) => v
          None => fallback
      }
  }
  ```

  A candidate rejected only for a missing bound still holds the name: it accepted the
  receiver, so the answer is `missing-bound` rather than a quiet call to something else
  that satisfies the bound.

  Adding a matching function or callable field may turn a previously valid unqualified
  call into `ambiguous-call`. It never silently changes the function that call selects.

  Candidacy follows the receiver's type, never the import list, so adding an import can
  never change what an existing dot-call means. The cost is that a helper in a third
  module is written `utils.twice(b)` rather than `b.twice()`.
- **A name therefore carries several functions**, as long as no single argument could
  match two of them: `describe(p: Pixel)` and `describe(s: Sound)` coexist, and so do
  a `close` per resource in a module ([chapter 12](12-resources.md)). Two whose first
  parameters overlap is `duplicate-name`, naming the other one; a type parameter matches
  everything, so `f(n: Int)` and `f<T>(x: T)` overlap. A function with no parameters has
  nothing to resolve on and is always alone under its name, which is why `main` cannot
  be overloaded ([ADR-0037](../decisions/0037-surface-forks.md) §2).
- A function whose first parameter is `inout` is dot-callable on a `var` lvalue,
  `xs.push(7)` means `push(&xs, 7)`; the receiver position is the explicitness, so no
  `&` is written in dot form.
- A non-callable field never hides a UFCS function of the same name. A callable field and
  a matching UFCS function make the short spelling ambiguous; choose explicitly:

  ```wzi
  (handler.run)(job)     // field value
  run(handler, job)      // UFCS function
  ```

  On `maybe_handler?.run(job)`, choose inside a `match`; neither non-optional spelling
  preserves the `None` short circuit by itself.

Candidate viability is input-local
([ADR-0070](../decisions/0070-dot-call-viability-is-input-local.md)). It checks the receiver
and written arguments with the ordinary arity, label, default, argument-type, generic-bound,
closure, `inout`, and exclusivity rules. The result type and its surrounding expression do
not participate. A result-only type parameter that the inputs do not settle remains a
potentially viable candidate, so two input-compatible meanings are ambiguous.

The candidates are checked independently; a failed probe cannot constrain or diagnose the
other candidate. After an explicit field or UFCS spelling selects the meaning, ordinary
result inference, formatting, trait, collection-key, resource, effect, and flow checks may
still diagnose that choice. The two ambiguity edits require a human choice and are not
applied by `wzi fix`.

A field/UFCS collision nested in a candidate's written argument is not recursively selected
using the candidate's context. Failures downstream of that unknown choice leave the
candidate potentially viable; independent arity, label, `inout`, sibling-type, and input
obligation failures still reject it. Parser marks remain invalid input. Explicitly spelling
the outer call restores ordinary inference for the inner call.

## `inout` parameters

```wzi
fn push_twice(list: inout List<Int>, x: Int) {
    list.push(x)
    list.push(x)
}

var xs = [1]
push_twice(&xs, 7)     // xs == [1, 7, 7]
```

`inout` is **call-by-value-result**, not a reference: the argument's value is copied in,
the body works on its own copy, and the copy is written back when the callee returns.
That keeps value semantics exact, because nothing the callee does is visible through any other
name while it runs, and it is the whole of the rule, so the write-back happens on *every*
return, an `Err` or an early `return` as much as a fallthrough. There are no pointer or
reference types and nothing to dereference: `*T`, `*const T`, `&T` or `&mut T` in a type,
and `*p`, `&raw const p` or `&raw mut p` in an expression, are `no-pointers`, which
names `inout` as the way to change a caller's value. The operand of a refused pointer
expression is still checked. `raw` remains an ordinary name, so passing `&raw` to an
`inout` parameter is valid.

The call site says so, and the place has to be one:

- **`&` at the call, always.** `push_twice(xs, 7)` is `inout-needs-ref`; `&` on a
  parameter that is not `inout` is `ref-not-inout`. Which arguments a call can change is
  something its reader should not have to look up.
- **A place, and a mutable one.** `&` takes a `var`, a field path, or an index:
  `&xs`, `&p.x`, `&xs[i]`, and paths through them. A `let` is `immutable`; anything that
  is not a place at all, like `&f()` or `&1`, is `invalid-place`.
- **Two phases.** A call evaluates the callee and every ordinary argument left to right,
  then takes exclusive access to each place passed `inout`, then runs the callee
  ([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)). An
  argument may read the place: `xs.push(xs.len())` and `f(&n, n)` are fine. A place an
  argument moved is gone by the time access begins (`use-after-move`), and an index an
  argument made invalid fails when the access begins. A panic or cancellation during
  argument evaluation happens before any access, so nothing is written back.
- **Exclusivity.** Nothing else may touch a place while the call holds it: passing two
  paths that might be the same place is `exclusivity`, and so is a closure, written in the
  arguments, that captures the place. So is an escaping closure written inside a non-escaping
  one in the arguments, for the whole call the non-escaping one is passed to, if it captures `p`
  while the call holds `p.left`, even to read `p.right`: bind the part it needs before the call,
  `let right = p.right`, and capture that. Two paths are disjoint only when *statically
  distinct fields* tell them apart, `both(&p.a, &p.b)` is fine, `both(&xs[0], &xs[1])` is
  not, because an index is a value and the rule does not evaluate one to decide whether a
  program is legal.
- **Only called, never passed.** A function with an `inout` parameter is not a value:
  `let f = bump` is `inout-fn-value`. A `fn(Int)` type has nowhere to say that its
  argument is written back. A function with an interface bound is not one either
  (`bounded-fn-value`, [chapter 10](10-traits.md#calling-through-a-bound)).

A function whose first parameter is `inout` is dot-callable on a mutable place, and the
receiver is the `inout` argument, so `xs.push_twice(7)` is `push_twice(&xs, 7)`. On a `let`
it is `immutable`, at the receiver.

## `read` parameters

```wzi
resource Handle {
    name: String
}

fn close(handle: Handle) uses io {
    match handle {
        Handle(name: name) => print("closed {name}")
    }
}

fn count(handles: read List<Handle>) -> Int {
    handles.len()
}

fn main() uses io {
    let lights = [Handle(name: "key"), Handle(name: "fill")]
    print("{count(lights)} lights")   // 2 lights; both handles are still open
}                                     // closed fill, closed key
```

A parameter declared `read` lends its argument to the call: the caller keeps the value,
and the callee may only read it. For a value that can be copied, `read` and by value mean
the same thing. The mode matters for a linear value
([chapter 12](12-resources.md)), which a by-value parameter takes and a `read` parameter
leaves with its owner. By value stays the default.

- **No marker at the call.** `count(lights)` and `lights.len()` lend `lights`: nothing in
  the caller changes, so nothing is written. `&` on a `read` parameter is `ref-not-inout`.
- **Any expression.** A linear place, which is a binding or a field path through one, is
  borrowed where it stands and stays borrowed until the call returns. A later argument of
  the same call that moves it, or the same call passing it `inout`, is
  `resource-borrow-conflict`. Any other linear argument is evaluated into a temporary that
  the call owns and cleans when it returns or fails. An omitted `read` argument
  evaluates its default into the same kind of caller-owned temporary; the call site
  needs the authority its cleanup exercises.
- **Read only.** A `read` parameter is immutable like any other, so passing it `inout`
  is `immutable`. For a linear value, moving it, returning it, binding it to another name,
  matching on it, iterating it with `for`, and passing it by value are `read-param-moved`.
  Reading its copyable fields and passing it to another `read` parameter are fine.
  It is one plain name, so a pattern there is `read-pattern`.
- **The callee never cleans it.** On every exit, normal or abnormal, the argument is still
  the caller's to clean, so a function that takes a resource `read` needs no authority for
  that resource's `close`.
- **Only called, never passed.** A function with a `read` parameter is not a value:
  `let f = count` is `read-fn-value`, because a `fn(List<Handle>) -> Int` type passes its
  argument by value. Wrap the call in a closure when a function value is needed; the
  closure's parameter is by value and consumes a linear argument. Existing overloaded
  or cleanup-polymorphic prelude query names also require a direct call or a wrapper.
- **Interfaces.** A requirement may declare a `read` parameter, and an implementation must
  declare the same mode (`requirement-mismatch`).

The prelude's read-only queries whose receiver may hold a resource take it `read`: `len`
on `List`, `Deque` and `Map`, `contains_key` and `keys` on `Map`, `is_some` and `is_none`
on `Option`, and `is_ok` and `is_err` on `Result`. `read` is a parameter mode only where a
type follows it, so a binding or a function may still be named `read`.

## First-class functions

Functions are values with types written `fn(ParamTypes) -> Ret`:

```wzi
fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int {
    f(f(x))
}

fn double(n: Int) -> Int { n * 2 }

let y = apply_twice(double, 5)     // 20
```

A generic function is a value once its type arguments are known from the expected type:
for `fn twice<T>(x: T) -> (T, T)`, `let pair: fn(Int) -> (Int, Int) = twice` names
`twice<Int>`. A function whose `<resource T>` value may be abandoned is called, not passed
(`effect-polymorphic-value`), because its cleanup depends on the type argument
([chapter 10](10-traits.md#copyable-and-resource-parameters)).

Anonymous functions (closures) use the same keyword and infer their parameter types when
the context provides them:

```wzi
let inc = fn(n: Int) -> Int { n + 1 }
let evens = numbers.filter(fn(n) { n % 2 == 0 })
```

### Closure capture rules

A closure parameter is **non-escaping** unless the function stores or returns it (the
compiler infers this, so there is nothing to write). The capture rules
([ADR-0018](../decisions/0018-research-pass-refinements.md)):

A direct call is non-escaping only in the function's own synchronous body. A callback
captured by a nested closure or invoked from a spawned task is escaping, even when the
source use is written as `callback()`: the new closure or task, not the current call,
owns that use.

- A **non-escaping** closure may capture enclosing `var`s as `inout`, so accumulating
  in a loop-style HOF just works:

  ```wzi
  // fine: `map`'s callback parameter is non-escaping
  var total = 0
  let running = scores.map(fn(s) {
      total += s
      total
  })
  ```

- An **escaping** closure (stored in a struct, returned, kept for later) captures
  **immutable copies**, and mutating a captured variable inside one is a **compile
  error**, never a silent write to a dead copy. Creating it copies the whole of each
  variable it captures, whichever part its body uses:

  ```text
  error[escaping-capture]: `count` is captured by value in an escaping closure
   --> counter.wzi:3:26
  3 |     let handler = fn() { count += 1 }
    |                          ^^^^^
  ```

  For long-lived state, take and return values instead, as
  `wzi explain escaping-capture` says: `fn(state: State, event: Event) -> State`.

`spawn e` is exactly an escaping closure over `e` ([chapter 11](11-concurrency.md)), so it
inherits this rule rather than adding one: a spawned task captures copies, and can never
reach back into the frame that started it.

That reducer pattern, where handlers take and return values and the
runtime owns the state, is Wizzy's standard architecture for long-lived state. The compiler
reuses storage it finds unique in place instead of copying it. That is `implemented`: a value the
program still shares is copied. Nothing compares this pattern's speed with mutation.

### Function types and effects

A function type may carry a **row** after its result, the authority a call of it may
exercise: `fn() -> String uses fs.read`. A bare `fn` type in **parameter position**, by
value or `read`, is implicitly capture-polymorphic: `map`, `filter`, and `retry` accept
authority-free and authority-using functions alike, and forward their argument's full
capture summary. A bare `fn` type in a **struct field, an enum payload, a result, a type
argument, an `inout` parameter or a constant's annotation** has the empty row and means
authority-free; storing or returning a function that exercises authority requires the row
in its type. A smaller row flows where a larger one is
expected. Behavior facets remain flow-sensitive while concrete and become unknown when a
structural annotation erases them ([chapter 13](13-effects.md#a-function-type-carries-a-row)
owns these rules).

## Effect clauses (`uses`): enforced

A signature may carry an effect clause:

```wzi no-parse
fn read_config(path: String) -> Result<Config, fs.Error> uses fs.read { ... }
```

`wzi fmt` keeps the clause on the signature line while it fits the 90-column limit, and
moves it to its own indented line, with the opening brace below it, when it does not.
Effects inside a clause are always sorted, and a namespace is rolled up (`uses fs`) when
every effect under it is present.

The clause is an authority contract: reaching an undeclared authority kind is an error.
Private clauses must also omit unused effects; a public clause may reserve headroom.
[Chapter 13](13-effects.md) owns these rules and their diagnostics. For a complete body,
the compiler checks a bare signature for authority freedom, not referential purity.
`wzi fix` maintains the clauses.

Effects are **declared**, never built in. A module that owns effectful primitives
declares the effect they carry:

```wzi
effect ai                   // and `pub effect ai` to export the name
```

`std.io` declares `io`, `std.fs` declares `fs.read` and `fs.write`, `std.env` declares
`env`, `std.time` declares `time`, `std.random` declares `random`, `std.secrets` declares `secrets`. Declaring `fs.read`
also declares the namespace `fs`, which is what makes `uses fs` mean "everything under
`fs`", and only an effect namespace rolls up that way, so a declared `ai.ask` never
renders as `ai`.

An effect belongs to the module that declared it: it may be declared once, `pub effect`
exports the name, and no module may declare an effect under a namespace it does not own.
A clause is held to the one canonical spelling, so `uses fs.read, fs.write` is corrected
to `uses fs`.

A *declared* effect has no primitive to carry it, since every primitive is a compiler
builtin, so `effect ai` reserves the name and nothing can perform it. A public signature may reserve it under
[chapter 13's headroom rule](13-effects.md#pub-may-reserve-headroom).

Effects are transitive: a function has the union of its own primitive effects and those
of everything it calls, computed to a fixpoint (so recursion and mutual recursion are
fine).

### The rank-1 boundary

Higher-order functions are effect-polymorphic with nothing written: a bare `fn` type in a by-value or `read`
**parameter** position forwards whatever its argument does, so `map`'s bare-looking
signature is *polymorphic*, not a claim of authority freedom. Anywhere else (a struct
field, a return type, a list element, an `inout` parameter, which is a place the caller
keeps) a bare `fn` type means **authority-free**, and the compiler enforces it: a
function value exercising authority may be called, bound to a local, or passed to a
parameter the callee only *calls*, but stored or returned only under a function type
whose row admits that authority. That rule follows the value: a
bare parameter the callee stores or returns escapes too, so a parameter that is kept
writes its row (`handler: fn() uses io`), and a bare `fn` nested inside a parameter's
type (`List<fn() -> Int>`) is a data position, not a parameter. The polymorphism is
rank-1: only a declared function's own parameters forward, and a function type's
parameters never do.

A parameter written `handler: transfer fn(Request) -> Response` forwards the callback's
effects while requiring each direct caller to prove the callback can cross a task boundary.
The callback captures only transferable, copyable values or another `transfer fn` parameter;
the callee may then pass it into `spawn`. A declaration with such a parameter is called
directly because a function value has no slot for that transfer contract
([ADR-0247](../decisions/0247-a-transferable-callback-keeps-its-effects.md)).

A function whose result is a function type writes that type's row first and its own
clause after it: `fn logger() -> fn(String) uses io uses fs.read` returns a callable
that may print, and reading files is `logger`'s own authority.

## Entry point

`main` accepts either no parameters or one by-value `caps: Caps` parameter. It returns unit or
`Result<(), E>` where `E: Show`, and carries a `uses` clause like any function.
[Chapter 9](09-modules.md#standard-surface-inventory) owns the four signatures, root
grant, and entry ABI; [ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md)
fixes what the root contains. The standard modules narrow the root into capability values
([chapter 9](09-modules.md#standard-surface-inventory)).

Command-line arguments come from `std.env`. After the root call and ordinary cleanup,
the host maps an `Err` to displayed stderr text and process code 1. This is not a guest
`io` or `proc` operation
([ADR-0105](../decisions/0105-entry-errors-are-host-outcomes.md)).
