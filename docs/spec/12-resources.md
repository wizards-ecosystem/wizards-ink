# Wizzy Spec — 12. Resources (v0.2)

Decision: [ADR-0015](../decisions/0015-object-model.md) §resources, refined by
[ADR-0025](../decisions/0025-resource-cleanup.md). Design:
[design/resources.md](../design/resources.md).

Some values *are* unique in the world: a file handle, a socket, a database transaction, a
lock. Declaring the type `resource` makes that part of its public API — the compiler then
enforces it, and use-after-close stops being a class of bug.

```wzi
resource Ledger {
    name: String
    entries: List<Int>
}
```

A `resource` is a struct in every other way: same fields, same constructor
(`Ledger(name: "x", entries: [])`), same `.field` access, same pattern matching. The
keyword is deliberately rare — ordinary data never needs it.

## Non-copyable: using it by value moves it

```wzi
let l = Ledger(name: "audit", entries: [])
archive(l)          // ownership moves into archive
close(l)            // error[use-after-move]: this resource was already moved
                    //   note: moved here
```

Passing a resource to a function that takes it **by value** gives it away. So does
binding it to another name, returning it, or matching on it. What does *not* move it:

- reading a field — `l.name`
- passing it `inout` — `record(&l, 10)`, or the receiver of a dot-call whose first
  parameter is `inout`

## Must be consumed

A scope may not end with a resource still live:

```wzi
fn main() uses io {
    let l = Ledger(name: "audit", entries: [])
}   // error[resource-not-consumed]: this resource is still live where its scope ends
```

Consuming it means giving it to something that takes it by value. Every resource type
needs exactly one `fn close(r: T)` in the module that declares it, and taking the value
apart is how the chain ends:

```wzi
fn close(l: Ledger) uses io {
    match l {
        Ledger(name: name, entries: entries) => print("{name}: {entries.len()} entries")
    }
}
```

A type declared `resource` with no such `close` is `resource-without-close`. A module may
declare as many resources as it likes: `close` is resolved on its first parameter like
any other name ([chapter 5](05-functions.md)), so each resource has its own. A `pub`
resource needs a `pub` close, or nobody outside could end it.

Only these consume it. Everything else that could copy, drop or duplicate one is
rejected:

- `let _ = open(path)` — a resource is the one value `let _` may not throw away.
- A `_` covering a resource in a pattern, for the same reason.
- Moving one inside a `match` guard: a guard runs on arms that are not taken.
- Moving one from the right of `&&`, `||` or `??`, or from an `assert` message: those
  may never run, and a value moved on one path only is neither usable nor droppable.
- Passing one to a **generic** parameter — `fn sink<T>(x: T)` accepts any type, and a
  body that knows nothing about a resource could copy it, drop it, or store two of it.
  `Some`, `Ok` and `Err` are the exceptions.
- Moving out of an `inout` parameter: that value is the caller's.
- A **module-level** `let`, which lives forever and can be read as often as anyone likes.

Branches must agree. Consuming on one arm of an `if` and not the other is an error where
the scope ends, and using a value that *may* have been moved is an error at the use.

## Non-local exits clean up

`return`, a failing `try`, `break` and `continue` close whatever they leave behind, in
**reverse declaration order** — newest first ([ADR-0025](../decisions/0025-resource-cleanup.md)):

```wzi
fn combine(first: String, second: String) -> Result<Int, String> uses io {
    var a = try open(first)
    record(&a, 10)
    var b = try open(second)    // if this fails, `a` is closed on the way out
    let sum = total(&a) + total(&b)
    close(b)
    close(a)
    Ok(sum)
}
```

The implicit call is a call: its effects join the caller's, so `uses` still tells the
whole truth. A `close` may not abandon its own argument to itself: returning without
consuming it is `resource-close-escape`, and falling off the end without consuming it is
`resource-not-consumed`, like any other scope. It has to consume it on every path.

## Where a resource may live

A resource may be a binding, a parameter, a return, a field of another resource, or the
payload of an `Option` or a `Result`. Nowhere else — a `List`, a `Map`, a tuple, an
ordinary struct, a closure's captures, a `Task` or a `Channel` would all copy, drop or
compare it as if it were data:

```wzi
let xs = [open_a(), open_b()]
// error[resource-inside]: `List<Ledger>` puts a resource inside another type
```

`Option` and `Result` are how absence and failure are spelled, so they carry one. A value
of such a type is linear too, and it has no `close` of its own — a path that abandons one
is an error, because unwrapping it is the only way to know what to end.

A resource also has **none of the five derived traits** ([chapter 10](10-traits.md)): it
cannot be interpolated, compared, ordered, or used as a map key. Those are all questions
about data, and a resource is not data.

`Desc<T>` is an ordinary non-resource wrapper for this rule. `Desc<Ledger>` is
`resource-inside`, not a way to give a resource an order.

## Loops

Moving a resource declared outside a loop is `resource-moved-in-loop` — the next turn
would move it again. Creating and consuming one inside the body is fine, and `break` or
`continue` closes it on the way out — and only it: a jump leaves the loop, not the
function, so what was live above the loop is still live afterwards.

## What is not here yet

**A panic does not run cleanup.** The other four exits are program points the compiler
can name; a panic is not, and running guest code while the machine unwinds needs the same
re-entrant teardown the memory engine's drop machinery introduces. It lands with that
milestone ([ROADMAP](../../ROADMAP.md)).

The standard library has no resource types yet — `fs.read_text`/`fs.write_text` open and
close in one call. `fs.open` returning a `FileHandle` arrives with the capability runtime
in v0.3, where a handle is also an authority ([design/authority.md](../design/authority.md)).
