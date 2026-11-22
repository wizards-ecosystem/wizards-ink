# Wizzy v0.1 Spec, 2. Bindings, Mutation, and Value Semantics

This chapter defines how bindings are created and mutated, what value semantics promise,
and how `inout` and `read` pass values across a call.

Decisions: [ADR-0002 (let/var)](../decisions/0002-let-var-bindings.md),
[ADR-0003 (value semantics + inout)](../decisions/0003-value-semantics-inout.md).

## Bindings

A binding keyword is **always required** to create a variable:

```wzi
let name = "Wizzy"     // immutable: name is this value for its whole scope
var count = 0          // mutable: may be reassigned and mutated
```

- `let` bindings can never be reassigned, and their contents can never be mutated:
  `name = "Ink"` and `point.x = 5` (where `point` is `let`) are compile errors.
- `var` bindings may be reassigned (`count = 1`) and mutated (`count += 1`,
  `user.name = "Ada"`, `list.push(x)`).
- Bare `=` **never creates** a variable. Assigning to a name that doesn't exist is a
  compile error; typos cannot silently create bindings.

```wzi
var counter = 0
countr = 10            // error[unknown-name]: cannot find `countr`. Did you mean `counter`?
```

Types are inferred; an explicit annotation is allowed anywhere and required only when
inference has nothing to work from:

```wzi
let scores: List<Int> = []
```

## Shadowing

A new `let`/`var` may reuse a name from an **enclosing** scope (the inner binding shadows
the outer for its scope). Redeclaring a name in the **same** scope is a compile error.

## Value semantics

Every ordinary data type (structs, enums, `String`, `List`, `Map`, `Set`, `Deque`) has
**value semantics**:
assignment, argument passing, and returning are semantically **copies**. Mutation is never
observable through another variable.

```wzi
var a = Point(x: 1.0, y: 2.0)
let b = a              // b is its own independent value
a.x = 99.0
print("{b.x}")         // 1.0, always
```

The copy is semantic, not physical: the implementation shares storage until a mutation
actually needs a private copy (copy-on-write), and the compiler's uniqueness analysis
removes even that when it proves a value is uniquely held. Performance is an
implementation concern ([design/memory.md](../design/memory.md)); the *meaning* above is
unconditional and identical on every backend.

A binding holds its value until its block ends and a by-value parameter until its function
returns, whatever the value's type; passing, reading or destructuring a binding copies its value,
so the binding still holds it. A `read` parameter holds nothing, and an `inout` parameter's value
goes back to the caller's place, which holds it. A temporary, the value of an expression no
binding names, goes with whatever takes it: passed by value it becomes the parameter and is
released when the callee returns, lent to a `read` parameter it is released when that call
returns, bound it becomes the binding, destructured by a pattern each bound part becomes its
binding and each part matched by `_` is released at once, iterated by `for` it is held by the
loop until the loop ends while each element is the binder's until its turn ends, returned it
goes to the caller, and matched by `_` or `let _` it is released at once. Releases happen newest
first, in one sequence with the cleanup of resources, and every way out of a block releases the
same sequence ([chapter 12](12-resources.md#every-exit-cleans-up)). Only a release that retires a channel can
be observed, because it closes the values still queued in it; the engine may release any other
value earlier, at its last use, or reuse its storage, since no program can tell
([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)).

There is no way in v0.1 to create shared mutable aliasing. Future explicit constructs
(`Shared<T>`, actors) are the only planned ways to opt into sharing,
[design/concurrency.md](../design/concurrency.md).

## `inout`: in-place mutation across a call

To let a function mutate its caller's variable, the parameter is declared `inout` and the
caller passes it with `&`:

```wzi no-parse
fn sort(list: inout List<Int>) { ... }

var scores = [3, 1, 2]
sort(&scores)          // scores is now [1, 2, 3]
```

- The argument must be a `var` (or another `inout` parameter).
- Both ends are explicit: the signature declares the mutation; the call site shows it.
- Semantics are copy-in/copy-out: the callee works on the value and the result is written
  back when the call returns. The implementation passes a pointer; the semantics never
  reveal that.

## `read`: lending a value to a call

A parameter declared `read` borrows its argument for the call and leaves it with the
caller ([chapter 5](05-functions.md#read-parameters)). The call site writes nothing
because nothing in the caller can change, so value semantics are untouched: for a value
that can be copied, `read` and by value mean the same thing. The mode exists for linear
values ([chapter 12](12-resources.md)), which a by-value parameter takes from the caller.

## Inout paths

`&` accepts not just whole variables but **lvalue paths**, meaning fields, indexes, and
slices:

```wzi
heal(&party.members[i])        // mutate one element in place, through a call
increment(&scores["ann"])      // a map entry
sort(&xs[2..8])                // a slice of a list
```

The compiler generates the projection (and, under the hood, copies-on-write any shared
link in the chain exactly once). No annotation, no lifetime, no user-facing "reference"
concept, and paths cannot escape the call.

## Exclusivity

A call evaluates its callee and every ordinary argument left to right first, and only then
takes exclusive access to each place it passes `inout`
([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)). An
argument may therefore read, or even update, the storage the call is about to take:
`xs.push(xs.len())` is fine. While the call holds a place, no other access to overlapping
storage may occur:

- the same variable may not be passed `inout` twice;
- two `inout` paths may share a base only if they are **statically disjoint fields**
  (`&p.x, &p.y` is fine); two indexed paths into the same collection
  (`&xs[i], &xs[j]`) are rejected; use `xs.swap(i, j)`;
- a closure written in the arguments may run during the call, so it may not touch a place
  the call passes `inout`.

Violations are compile errors. Because Wizzy has no reference types and closures capture
by value ([chapter 5](05-functions.md)), exclusivity is enforced **entirely at compile
time**, and there are no runtime exclusivity checks anywhere.

## Compound assignment

`x += e` is exactly `x = x + e` (likewise `-=`, `*=`, `/=`, `%=`), requiring `x` to be a
`var` or `inout` target.
