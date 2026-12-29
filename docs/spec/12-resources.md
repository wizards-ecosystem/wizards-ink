# Wizzy Spec, 12. Resources (v0.2)

This chapter defines `resource` types: moves, cleanup on every exit, structural linearity,
and the one unwind that every exit shares.

Decision: [ADR-0015](../decisions/0015-object-model.md) §resources, refined by
[ADR-0025](../decisions/0025-resource-cleanup.md) and
[ADR-0082](../decisions/0082-linearity-is-structural.md), with map-literal collisions in
[ADR-0116](../decisions/0116-map-literal-collisions-are-explicit-abandonment.md). Design:
[design/resources.md](../design/resources.md).

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) extends this
same unwind with typed resource limits and exempt implicit-close admission, specified in
[chapter 7](07-errors.md#guest-call-depth-budget). The ownership rules below are unchanged.

Some values *are* unique in the world: a file handle, a socket, a database transaction, a
lock. Declaring the type `resource` makes that part of its public API, and the compiler then
enforces it, and use-after-close stops being a class of bug.

```wzi
resource Ledger {
    name: String
    entries: List<Int>
}
```

A `resource` has the ordinary struct surface: fields, construction
(`Ledger(name: "x", entries: [])`), field reads, and pattern matching. Its ownership
boundary is different: the declared resource is one linear leaf. A direct field access
may copy a `Copy` field, but cannot move a linear field out separately. A consuming
pattern takes the whole resource first and may then transfer its fields. The keyword is
deliberately rare; ordinary data never needs it.

## Non-copyable: using it by value moves it

```wzi
let l = Ledger(name: "audit", entries: [])
archive(l)          // ownership moves into archive
close(l)            // error[use-after-move]: this linear value was already moved
                    //   note: moved here
```

Passing a resource to a function that takes it **by value** gives it away. So does
binding it to another name, returning it, or matching on it. What does *not* move it:

- reading a `Copy` field, as in `l.name`; moving one of a resource's linear fields directly
  is rejected because the resource is one closeable leaf
- passing it `inout`, as in `record(&l, 10)`, or the receiver of a dot-call whose first
  parameter is `inout`
- passing it to a `read` parameter, as in `describe(l)` for
  `fn describe(l: read Ledger) -> String`, or the receiver of a dot-call whose first
  parameter is `read`, as in `ledgers.len()`
  ([chapter 5](05-functions.md#read-parameters)); the place stays borrowed until the call
  returns, so a later argument of that call that moves it or passes it `inout` is
  `resource-borrow-conflict`

## Every live leaf is consumed or cleaned up

A live resource may be moved to an explicit consuming operation or abandoned to the
scope's deterministic cleanup. Normal scope end uses the same cleanup protocol as every
other exit:

```wzi
fn main() uses io {
    let l = Ledger(name: "audit", entries: [])
}   // implicitly calls close(l)
```

Explicitly consuming it means giving it to something that takes it by value. Every
resource type needs exactly one `fn close(r: T)` in the module that declares it; this is
the leaf operation implicit cleanup calls. Taking the value apart is how that chain ends:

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
resource needs a `pub` close, or nobody outside could end it. A resource whose `close` has
an interface bound, its own or its conformance's, is refused with `bounded-close` until a
later record admits it: cleanup runs `close` where no call chooses a conformance
([chapter 10](10-traits.md#calling-through-a-bound)).

`let _ = expression` and a `_` pattern explicitly abandon the owned value at that point;
they run its structural cleanup immediately rather than silently dropping it.

Ownership also begins when an expression produces a linear value before the surrounding
expression has finished. The compiler keeps each such intermediate in a typed implicit
owner until a constructor, collection, call, field operation, or destination takes it.
If a later operand fails, panics, reaches a resource limit, is cancelled, or requests exit, all
earlier intermediates are cleaned newest first. A successful transfer clears the
intermediate owner, so the destination is the only owner and cleanup runs exactly once.

Using the value never silently copies it. The following are rejected:

- Moving one inside a `match` guard: a guard runs on arms that are not taken.
- Moving one from the right of `&&`, `||` or `??`, or from an `assert` message: those
  may never run, and a value moved on one path only is neither usable nor droppable.
- Passing one to a function's plain `<T>`, which admits only copyable types
  (`copyable-type-argument`). A `<resource T>` parameter may consume or forward its value
  once ([chapter 10](10-traits.md#copyable-and-resource-parameters)).
- Moving out of an `inout` parameter: that value is the caller's.
- A **module-level** `let`, which lives forever and can be read as often as anyone likes.

Branches must agree on which places remain live. Using a value that may have been moved is
an error at the use; each branch's remaining leaves are cleaned up when that branch exits.
A branch that leaves the function, through a `return` or a call of type `Never` such as
`panic` or `exit`, never reaches the join and takes no part in that agreement; that exit
closes what it leaves live. This follows where control goes, not the branch's type: a
block that panics before its last statement leaves too, while a hole (`???`) stands for
the value it will produce and is not an exit. A branch that ends in `break` or
`continue` carries its state to the loop's exit or to its next pass, and must agree with
every other path that arrives there.

## Every exit cleans up

Normal scope end, `return`, a failing `try`, `break`, `continue`, panic, resource-limit,
cancellation, and process termination close whatever they leave behind, newest first
([ADR-0082](../decisions/0082-linearity-is-structural.md)). The same sequence releases every
binding of the scope, not only resources: a channel handle held to the end of a block is
released in its place among the closes, and when it is the channel's last handle the values
queued in the channel are closed right there, oldest first, before the next older owner
([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)). A binding whose type is a
`resource` type parameter gives its value up when it passes it on, so in such a function a
channel is released where the resource in its place would be closed. A callee whose parameter names
the channel's own type holds it, as any by-value parameter does, until it returns. An abrupt exit releases
exactly the owners the normal end would release at that point, in the same order. All owners
use one reverse ownership-acquisition order: expression intermediates acquire ownership when
evaluated, and named bindings when declared:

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

A call transfers ownership when the callee enters. If entry fails, the caller closes
the arguments it still owns, including the last one evaluated. This holds for an ordinary
function, an interface requirement and a function value
([ADR-0248](../decisions/0248-a-refused-call-keeps-its-arguments-in-the-callers-cleanup.md)).

The implicit call's authority and behavior facts join the caller's full capture summary.
For a generic resource, the compiler substitutes the resource's type arguments into
its `close` function's cleanup captures. Type arguments that reach no cleanup contribute
no cleanup effects. The implicit call is exempt from guest-call depth.
An explicit guest close and any ordinary helper inside close use the same task budget. No
fresh allowance is granted, and admitted guest permits remain occupied until retirement.
If a helper reaches the limit, remaining cleanup continues with the typed primary or
suppressed cause; entry is guaranteed, arbitrary cleanup work is not. A `close` may not
abandon its own argument back to implicit cleanup and re-enter itself: returning without
structurally consuming the argument is `resource-close-escape`. It has to consume it on
every path, and only by taking it apart with the resource's own constructor pattern in its
parameter, a `match` or a `let`
([ADR-0170](../decisions/0170-a-close-takes-its-argument-apart-and-never-closes-it-again.md)).
In a `match` on the argument, every arm's pattern must be that constructor; an or-pattern
counts when every alternative is that constructor. Moving the argument into a binding, an
aggregate, a call or `_`, matching it with a binding pattern, or declaring the parameter
`_` would hand it back to the same `close`, and is the same error.

A `close` that fails before taking its argument apart never closes that argument again.
The argument is cleaned field by field, not re-closed: once the `close`'s other owners are
cleaned, each linear field of the argument is cleaned in reverse field order. The
`close`'s failure is the primary cause, or is suppressed under one already unwinding, like
any other cleanup failure, and the rest of cleanup still runs. Once the argument is taken
apart, its fields belong to the pattern's bindings and wildcards like the fields of any
other destructured value. An explicit `close` refused entry at the call-depth limit has
not started, so its argument is cleaned like the argument of any other refused call.

An `inout` argument is *taken* for the duration of the call and written back when the call
returns ([ADR-0003](../decisions/0003-value-semantics-inout.md)). Panic, resource-limit,
cancellation, or termination never returns, so it never writes back, and the frame that took the value
is the one that closes it. That is why a function borrowing a linear value carries its
`close`'s authority even when nothing on its ordinary path closes anything:

```wzi
fn record(l: inout Ledger, amount: Int) uses io {
    l.entries.push(amount)      // and if this frame panics, it closes `l`
}
```

The clause covers the abnormal exit: this frame can be the last one holding the ledger.

A primitive is an owner too. Calling one transfers its by-value arguments into the call;
the result and a successful `inout` writeback move their values back out. A `read`
argument is never transferred, so the primitive never cleans it. Any linear part
left behind is structurally cleaned in reverse parameter order before the result or failure
is delivered. Until that delivery, a linear result is itself owned by the call and is
cleaned if an earlier argument cleanup fails. A primitive's panic performs no `inout`
writeback, and host-language destruction is never a substitute for Wizzy `close`.

## Structural linearity

A tuple, struct, enum, `List`, `Map`, or `Deque` is linear when any value it may contain is
linear. `Option` and `Result` follow this ordinary enum rule; they are not checker
exceptions. A linear aggregate moves on a by-value use and cannot satisfy `Copy` or any
operation trait its resource leaves do not satisfy.

Pattern binding and matching transfer ownership to the bound pieces. In an ordinary
structural aggregate, extracting a linear field or element is a partial move tracked by
its place; it cannot be read again until the whole value is reassembled. A declared
resource remains one linear leaf: direct extraction of one of its linear fields is
rejected, while a consuming pattern first takes the whole resource and then transfers its
fields. A `for` over a linear iterable consumes it and moves each element into the binder; a
`for` over a copyable one holds it until the loop ends.
Operations such as `pop` and `remove` transfer ownership rather than copying.

A struct update `Type(..base, field: value)` uses its base by value, so a linear base
moves whole and is unavailable afterwards, a partially moved base cannot be used at all,
and a replacement for a linear field is `resource-overwritten`: the base's live value of
that field would otherwise be discarded. If a replacement fails, panics, or is cancelled,
the base the update already took is cleaned like any other intermediate.

Assignment may restore a linear place once every linear part of its current value was
moved: the moved place itself, or an ancestor whose remaining parts are only non-linear
data, which is released once the replacement is ready
([ADR-0168](../decisions/0168-a-value-whose-linear-parts-moved-may-be-replaced.md)). A
part counts as moved through ordinary structs and tuples field by field; an enum, a
collection or a `resource` type parameter counts only when it was moved whole.
Assignment cannot overwrite a live linear place or an ancestor that still holds one
(`resource-overwritten`): consume or explicitly abandon every live linear part first. This
keeps normal-path cleanup written down and prevents a replacement from silently
discarding a live sibling.

Abandoning an aggregate recursively closes its live resource leaves in deterministic
reverse order: fields/payloads back to front, lists/deques back to front, and maps in
reverse insertion order. Moved paths are skipped. Only a declared `resource` supplies a
leaf `close`; an aggregate does not need a compiler-known close function.

A closure still cannot capture a resource until the language has a linear callable type.
A spawned task can: `spawn f(r)` moves `r` into the task when its type is `Transfer`
([chapter 11](11-concurrency.md#crossing-between-tasks)). `Task` and `Channel` require
`Transfer`, so a resource made of transferable parts moves through them, and a resource
holding a function or a task or channel handle stays on its task. Map keys and set
elements require `Hash` and `Copy`, which likewise excludes resources.

A resource has none of the derived traits but `Transfer` ([chapter 10](10-traits.md)): it
cannot be copied, interpolated, compared, ordered, hashed, or owned by an identity as
`Data`, and it crosses to another task only by move.

## Loops

Moving a resource declared outside a loop is `resource-moved-in-loop`, because the next turn
would move it again. Creating and consuming one inside the body is fine, and `break` or
`continue` closes it on the way out, and only it: a jump leaves the loop, not the
function, so what was live above the loop is still live afterwards.

Every turn must end with each place declared outside the loop as the turn found it, at the
end of the body and at every `continue`, and a `while` condition belongs to the turn it
starts. Giving a value back to a place moved before the loop, on any path through the
turn, is `resource-overwritten` at the first such assignment, because the next turn would
overwrite it; give it back after the loop instead. A `loop`
ends only at a `break`, so what follows it sees the state of its breaks alone.

## Foreign resources

A resource of a [component](15-foreign-boundaries.md#instantiating-a-component) is an ordinary
linear `resource` the declaration generates, with the `close` it generates: a WIT `own` is
closed exactly once, a `borrow` is a `read` parameter, and the instance is itself a resource whose
`close` drops the store. A trap closes the instance's resources at the boundary, and a resource
whose instance is gone closes as a no-op.

A `resource R cleanup "symbol"` of a [binding](15-foreign-boundaries.md#calling-a-binding) is a
linear resource holding the library's handle as an `Int`, with a generated `close` that calls the
cleanup symbol. A binding function takes it `read`, so only `close` consumes it; it is task-bound
unless the clause ends `transfer yes` ([ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md)).

## Unwind implementation

Language law requires the same explicit unwind state machine for normal scope end,
`return`, failing `try`, `break`, `continue`, panic, resource-limit, cancellation, and termination
([ADR-0082](../decisions/0082-linearity-is-structural.md)). Cleanup is shielded from
cancellation, may suspend, and continues after attaching a cleanup failure as suppressed.

The compiler emits structural cleanup plans for typed named and expression owners; it does
not discover ownership by scanning runtime values. Both runtime paths execute the shared
re-entrant protocol. Normal end, named exits, panic, resource limit, VM cancellation, and
process termination preserve reverse cleanup order. In each case, a cleanup failure is
suppressed under the primary signal and cannot skip later cleanup.

The standard library's resources are `fs.File`, opened through a directory capability,
`process.Child` and `process.Pipe`, `net.Listener` and `net.Socket`, and `Revoker`; `close(file)` ends a
file, `close(socket)` ends a connection, and `close(revoker)` revokes the view it was made with.
A handle is also an authority ([design/authority.md](../design/authority.md)), so a live
`File` closes exactly once on a normal return, a failing `try`, a panic, cancellation,
a resource limit and termination. Their `close` is not Wizzy source: each is the primitive
the compiler registers for the type, which `close(file)`, `file.close()` and structural
cleanup all run, and nothing in the prelude declares it.
