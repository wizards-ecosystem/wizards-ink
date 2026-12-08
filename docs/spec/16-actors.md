# Wizzy Spec, 16. Actors (M6, designed and not built)

An actor is state that only its own functions can reach. Every call on it waits for its reply,
and the actor serves one call at a time, to its end. Nothing in this chapter compiles yet:
`actor` is a reserved word the parser refuses ([STATUS.md](../../STATUS.md#specified-but-not-implemented)).

Decision: [ADR-0232](../decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md),
under [ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md); rules: [Wizzy Core §6.5](../formal/core.md#65-actors).

```wzi no-parse
actor Counter {
    var value = 0

    fn increment() {
        value += 1
    }

    fn current() -> Int {
        value
    }
}

fn main() uses io {
    let counter = Counter()
    scope {
        for _ in 0..1000 {
            let _ = spawn counter.increment()
        }
    }
    print("count: {counter.current()}")      // count: 1000, on every run
}
```

More: [a cache whose caller survives its crash](../../examples/future/actor_cache.wzi),
[a worker pool](../../examples/future/actor_pool.wzi), [an actor holding a resource](../../examples/future/actor_ledger.wzi).

## Declaring an actor

```wzi no-parse
pub actor Book {
    let name: String                 // supplied at construction, never changes
    var ledger: Ledger               // supplied at construction
    var writes = 0                   // starts at 0

    pub fn record(amount: Int) {
        ledger.entries.push(amount)
        writes += 1
    }
}
```

An actor is declared at module level with fields and functions. A field is a `var` or `let`
with a type, an initializer, or both. Inside the actor's functions a field is named bare, like
a variable the function holds: a `var` field is read, assigned and lent `inout` as an `inout`
parameter is, and a `let` field is never assigned, moved or lent `inout` (`immutable`). No other
code can name a field: `book.writes` is `error[actor-isolation]`.

A field's type must be one that may cross between tasks (`Transfer`, [chapter 10](10-traits.md)),
except that it may also hold actors. A function value, a task, a channel or a capability that has
not been delegated is `error[actor-field-type]`. An actor has no type parameters and conforms to
no interface.

## Constructing an actor

`Book(name: "march", ledger: l)` supplies the fields without an initializer, by the struct
construction rules ([chapter 3](03-types.md#structs)), and returns the actor's **handle**. The
arguments are evaluated where they are written, then the initializers in order; an initializer
may name the fields above it. All of this runs in the constructing task, and a failure there
creates no actor. A construction is not a constant expression, and neither the constructor nor
an actor's function is a function value.

The handle's type is the actor's name: `fn audit(book: Book)`, `List<Worker>`,
`Map<String, Cache>`. A handle is `Copy` and has no other trait: it cannot be shown, compared,
hashed, sent on a channel or returned from a task.

## Calling an actor

`book.record(5)`, or `record(book, 5)`, is a call. It joins the actor's line, first come first
served, and the caller waits. When the actor is free, the call runs as a **turn** on a task of
its own, with a fresh call-depth count, and its result comes back as the call's value. Then the
next caller in line is served. Inside the actor, `record(5)` without a handle is an ordinary call
in the same turn.

- **Every call waits.** There is no message that returns before the actor has served it, so a
  caller can never get ahead of the actor and the line never holds more than one call per
  waiting task. To overlap calls, `spawn` them.
- **One turn at a time, to its end.** A turn that waits, on a channel, on the host or on another
  actor, still holds the actor: no other call starts until it returns. Between two lines of an
  actor's function, the fields change only by those lines.
- **What crosses.** An actor's function takes its parameters by value (`read` or `inout` is
  `error[actor-parameter-mode]`), and every parameter and result must be `Transfer`
  (`error[actor-crossing]`). Data is copied and the caller keeps its own; a resource moves. A
  handle is not `Transfer`, so no handle passes into or out of an actor's function.
- **Effects.** A call has the effects of the function called, and it may suspend. The actor's
  own capabilities are the ones its constructor received.

## When an actor stops

An actor lives while any handle to it is held, and stops where the last one is released, at the
point a channel would be ([chapter 11](11-concurrency.md#crossing-between-tasks)): the end of the
block of the binding that held it, the return of the function whose parameter held it, or the
assignment that overwrote it. Its fields are cleaned up right there, last field first, in the
releasing task, so a resource it holds is closed where the text shows. A function that may
release a handle carries the effects of that cleanup.

```wzi no-parse
fn report() uses io {
    let book = Book(name: "march", ledger: open_ledger())
    book.record(5)
    print("report ends")
}                                    // the ledger closes here, after "report ends"
```

No actor belongs to a scope, and none outlives every handle to it. Because a handle reaches an
actor only through its constructor, handles between actors never form a cycle: when the last
one goes, no call is waiting and no turn is running. The price is that a registry where actors
sign up at run time cannot be written.

## When a turn fails

A panic, a resource limit or a component trap in a turn ends the turn; its arguments and the
actor's fields are cleaned up, and the actor has **failed** for good. The caller, every caller
still in line, and every later caller raise the actor's failure at their call. Inside
`supervise` the call gives `Err(fault)` instead ([chapter 7](07-errors.md#supervised-domains)).
To start again, build a new actor and replace the handle:

```wzi no-parse
match supervise { cache.square(n) } {
    Ok(s) => print("{n}: {s}")
    Err(fault) => {
        print("{n}: {fault.message()}")
        cache = SquareCache()
    }
}
```

## Cancellation and deadlock

A caller cancelled while it waits in line leaves the line at once and cleans its arguments. A
caller cancelled while its turn runs waits for the turn to end, then cleans the result: a turn is
never cut in half, so the next caller never sees half-changed fields. Only process termination
cancels a turn; the actor then stops, and a later call on it panics.

When nothing in the program can run, the deadlock panic counts callers in a line or awaiting a
reply as blocked and reports the chain of waits through each actor and its turn. Two actors
cannot wait on each other, because neither can hold a handle that leads back to itself.

Not in this design: a send that does not wait, a turn that lets other calls in while it waits, a
restart the runtime performs on its own, a choice of the core an actor runs on, and replacing an
actor's code while the program runs ([ADR-0232](../decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md#rejected)).
