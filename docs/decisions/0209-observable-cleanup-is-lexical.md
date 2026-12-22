# ADR-0209: Observable cleanup is lexical

- Status: accepted
- Date: 2026-11-15
- Amends: [ADR-0010](0010-memory-optimized-rc.md) ("deterministic last-use frees" holds for a
  value no program can observe being freed, not for one that reaches a channel),
  [ADR-0018](0018-research-pass-refinements.md) and
  [ADR-0140](0140-teardown-retires-through-bounded-synthetic-turns.md) (the budgeted deferred
  queue never holds a value that reaches a channel, which is drained where it is released, so
  `unbudgeted_drained` can be nonzero in a program that uses channels),
  [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md) (a value left in a buffer is
  closed when the channel's last handle is released at its lexical point), and
  [ADR-0145](0145-wir-m-states-every-move.md) (the ownership pass turns a last use into a transfer
  only for a value that cannot reach a channel; for one that may, the engine decides at run time)
- Amended on 2026-11-21 by its note at the end: a lent parameter holds nothing, every exit releases
  one sequence, a loop holds its iterable until it ends, a pattern copies a binding and consumes a
  temporary, and the costs and the measurement are stated
- Amended on 2026-12-19 by its second note at the end: native code holds a tested binding whose
  type can hold a channel to its block's end and decides that from the type
  ([ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md))
- Amended on 2026-12-22 by its third note at the end: a value whose type is a `resource` type
  parameter moves at every instance, so its binding holds nothing once it is passed on

## Problem

A `Channel<T>` handle is `Copy`, so a binding that holds one is not an owner in the linear sense,
yet the channel owns the values queued in it, and when its last handle goes the queue is closed:
each queued resource's `close` runs, and a `close` can print, write a file or fail. Until this
record, a handle went when the ownership pass decided it was dead, at its last use, or later,
when the deferred-drop queue reached it. So what a program printed depended on the compiler's
liveness analysis and on the drop budget, and would change again under borrow inference,
regions, monomorphization or a second compiler. Function values and generic code make this
worse, because a closure of type `fn() -> Int` or a value of a type parameter `T` can hold a
channel while its type says nothing about it.

## Program

Every program below shares `resource Ledger { name: String }`, whose `close` prints
`closed {name}`, and `fn filled(name: String) -> Channel<Ledger>`, which returns a channel of
capacity 1 holding one ledger. The full program is
`crates/wizc/tests/programs/laws/observable_cleanup_is_lexical.wzi`; the dropped-channel program is
`crates/wizc/tests/programs/laws/a_dropped_channel_closes_its_buffer_in_the_dropping_task.wzi`.

```wzi no-parse
fn fill() uses io {
    let ch: Channel<Ledger> = channel(3)
    ch.send(Ledger(name: "a"))
    ch.send(Ledger(name: "b"))
    ch.send(Ledger(name: "c"))
    print("fill returns")
}
```

Before this record it printed `closed a`, `closed b`, `closed c` and then `fill returns`, because
`ch` was dead after the third `send`. Now it prints `fill returns` first: `ch` holds the channel
until `fill`'s block ends.

| Case | Before | Now |
| --- | --- | --- |
| `{ let ch = filled("x"); take(ch); print("after the call") }` where `take` is the last user | after `main ends`: the copy moved into `take` was released when `take` returned, but its node went to the deferred-drop queue, which drained only at teardown | after `after the call`, when the block ends |
| `{ let b = Box(ch: filled("x")); print("the struct holds {count(b.ch)}") }`, a struct holding a channel | before that line printed, once `count(b.ch)` had read `b` for the last time | when the block ends |
| `{ let f = keeper(filled("x")); print("{f()}"); print("last used") }`, a closure of type `fn() -> Int` holding one | right after the call `f()`, before its result printed | after `last used`, when the block ends |
| `fn hold<T>(x: T) { let y = x; ...; print("hold ends") }` called with a channel | when `hold` returned | when `hold` returns: the parameter holds it until then |
| `let ch = filled("x"); take(ch); print("main ends")` in `main` | after `main ends`, but only because the deferred-drop queue drained the frame at teardown | after `main ends`, because `ch` holds it until `main`'s block ends |
| `print("{count(filled("x"))} printed")`, a temporary argument | when `count` returned | the same, now by rule: the temporary became `count`'s parameter, so it is released when `count` returns, before the line prints |

The temporary cases are pinned one per line in
`crates/wizc/tests/programs/laws/a_temporary_goes_with_what_consumes_it.wzi`: an argument, a
by-value receiver, a `match` scrutinee that an arm binds and one that a wildcard matches, a list
iterated by `for`, a field read from a temporary struct, a `return` value, a `spawn` operand
(the rules apply inside the child), `let _`, and a temporary list lent to `len`. Before this
record a bound scrutinee, a loop element and a returned channel all closed after `main ends`,
through the deferred queue; now each closes when its binding's block ends.

## Decision

A named binding holds its value until its block ends, a parameter until its function returns,
and values are released newest first in one sequence with resources, for every value: passing
or reading a named binding copies its value, so the binding still holds it. A temporary has no
binding, so it goes with whatever takes it: passed by value, as an argument or a receiver, it
becomes the parameter and is released when the callee returns, as a moved argument is in Rust;
lent to a `read` parameter or a borrowing receiver, it is released when that call returns; bound
by a `let`, a pattern or a loop, it becomes that binding; returned, it goes to the caller's
destination; matched by a wildcard or `let _`, it is abandoned at once. A `match` holds its
scrutinee until the arm that binds it ends. When a release removes the
last value reaching a channel, the channel's queued values are closed right there, oldest first,
in the releasing task, as the next steps of the same cleanup sequence, and never through the
deferred-drop queue; unwind, cancellation, scope exit and `supervise` follow the sequence
resources already use. As an as-if rule for engines, a value that cannot reach a channel may be
released earlier, moved instead of copied, or reused in place, because no program can observe
when that happens; last-use release, copy-to-move and in-place reuse are optimizations of the
engine, not semantics. The engines decide "may reach a channel" in two layers. Statically, a
binding whose type contains `Channel<_>` is always kept to its block's end; a binding whose type
is a function type or mentions a type parameter is tested at its last use; any other binding keeps
the last-use treatment. At run time every heap object carries one cached answer to "reaches a
channel": a channel reaches one, an aggregate or closure reaches one when a part does, a closure
with a shared cell counts as reaching one, and the answer is forgotten whenever the object's
payload is handed out for writing. A tested binding whose value reaches a channel at its last use
leaves a copy in a shadow register that the block's cleanup releases. Until any shadow has been
filled, a block end whose only owners are shadows is one instruction that tests one flag.

## Rejected

- **Specifying last-use retirement exactly.** It would make the ownership pass's liveness part of
  the language: every change to borrow inference, regions, monomorphization, inlining or a second
  compiler would have to reproduce the same last uses forever, and the deferred-drop budget would
  have to be specified as well, since it moved closes past the last use (the `take(ch)` row).
- **Lexical release for every value, with no as-if rule.** Exact and simple, but a dead binding
  passed by value would always share its storage with the callee, so every write in the callee
  would copy first. That ends in-place reuse under value semantics, the reason ADR-0010 chose
  reference counting with reuse.
- **A static-only rule over every closure and generic local.** Keeping every `Fn`-typed and every
  generic local to its block's end, with no run-time test, gives up last-use moves and reuse in all
  generic and higher-order code, the prelude's `map`, `filter`, sorting and collection helpers
  included, to protect the rare value that holds a channel.
- **Making a channel with a linear payload linear, with split sender and receiver ends.** Linear
  values already clean up lexically, so the timing question would disappear, but a handle could no
  longer be shared by copying it: two producers need two senders, which is a new channel design,
  and programs such as `examples/v0.3/pipeline.wzi` would change shape. It stays on file for M6's
  channel design ([ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)).
- **"Reaches a channel with a linear payload" as the run-time test.** A `channel()` written in
  erased generic code cannot know its payload type at run time; holding a channel that buffers only
  copyable values a little longer is unobservable.

## Interactions

- **Memory:** one byte per heap object (a header field), one store each time `make_mut` hands out
  a payload, and a walk of the object graph when a tested binding is last used and its object's
  answer is not cached; nothing at all while no channel is live. A value that reaches a channel is
  drained whole where it is released instead of through the per-turn budget.
- **Effects:** none. A function holding a channel of resources already carried their `close`'s
  authority.
- **Authority:** none.
- **Concurrency:** a channel retires in the task that releases its last handle, at the lexical
  point of that release; a task's own bindings are released when it ends, in the same sequence.
- **Tooling:** none.
- **Native and component boundaries:** a body with a channel-typed binding is not compiled
  natively, because native cleanup does not run a retiring channel's queue in its sequence; such
  bodies are concurrency code that already crossed into the VM at every channel operation. A
  function-typed or generic binding's body keeps its native code, which keeps no value to its
  block's end, so it runs natively only while no channel is live and leaves native code at its
  next return to the VM once one is; with no channel live no value can reach one, so the native
  early release is unobservable. A body the native tier calls directly from native code receives every
  channel it can reach through its parameters, which hold their values until it returns, and it
  cannot create a channel, so none of its own releases retires one. A foreign function never holds
  a channel, because a channel crosses no foreign boundary.
- **Self-hosting:** none.

## Migration status

Lands under the M3 surface. A program whose output depended on when a channel with queued
resources retired now prints those closes at the end of the block that held the last handle, or
at the return of the callee a temporary was passed to; the corpus programs that showed the old
order were re-recorded.

## Acceptance

`crates/wizc/tests/programs/laws/observable_cleanup_is_lexical.wzi`,
`crates/wizc/tests/programs/laws/a_temporary_goes_with_what_consumes_it.wzi` and the four
`crates/wizc/tests/programs/laws/` programs re-recorded with it, run by `crates/wizc/tests/corpus.rs`
on the VM and the native tier, which must agree.

## Rationale

The rule makes cleanup that a program can observe a property of its text, as resources already
were. Where no channel exists it costs one instruction at each block end that holds a tested
binding: the run-time test is skipped while no channel is live, and a binding whose type cannot
reach a channel is compiled exactly as before. The cached per-object answer keeps the test to one
read of the reference-count word for a value seen before, and forgetting it at
`make_mut` is sound because an object is written in place only through a unique path from a
binding, and every hop of that path passes through `make_mut`.

## Revisit if

The memory benchmarks, or a corpus of channel-heavy programs, measure the run-time test or the
whole-value drain of channel-reaching values at more than a few percent of time or allocations, or
a program shows a write path that bypasses `make_mut`. Either justifies reconsidering the static
part of the rule or the split-ended channel of the rejected list.

**Amended 2026-11-21 by this note.** The second reading of the M3 audit of this record confirmed
that the VM broke it on every abrupt exit, in loops, for lent parameters and for destructured
bindings, and that five of its sentences said more, or less, than the law. The implementation is
fixed at the root and the corpus programs below pin each case. Eight changes.

- The Decision's "a parameter until its function returns" reads: every by-value parameter until
  its function returns. A `read` parameter holds nothing and an `inout` parameter's final value
  goes back to the caller's place, as `[R-CALL]` already said; the caller's binding is the owner.
  As accepted, the checker made every non-linear parameter an owner, so a function with a `read`
  or `inout` parameter whose type holds a channel compiled to an image the verifier refused.
- The Decision's "bound by a `let`, a pattern or a loop, it becomes that binding" and "A `match`
  holds its scrutinee until the arm that binds it ends" read: bound by a `let` it becomes that
  binding. Destructured by a pattern, in a `let` or a `match` arm, it is consumed: each part the
  pattern binds belongs to its new binding, so an arm holds what it binds until the arm ends, and
  a part matched by `_` is released at once, at the end of the statement or before the arm runs.
  Destructuring a named binding binds copies, and the binding keeps its value until its block
  ends. Iterated by a `for` loop, it is held by the loop for as long as the loop runs and released
  when the loop ends, after the last iteration, at a `break` or on an abrupt exit, in the block's
  sequence; a named iterable stays with its binding. The binder holds one element per iteration,
  a copy of a copyable element, and releases it at the end of that iteration. A linear iterable
  keeps its consuming rule.
- The Program's "Before this record a bound scrutinee, a loop element and a returned channel all
  closed after `main ends`, through the deferred queue; now each closes when its binding's block
  ends" reads: now a bound scrutinee closes when its arm ends, a returned channel when its
  binding's block ends, and a loop element when the loop that holds its list ends, which for the
  one-element list of that program is also the end of its iteration. The matrix row of
  `docs/formal/arguments.md` that said the same is corrected with it.
- The Decision's "unwind, cancellation, scope exit and `supervise` follow the sequence resources
  already use" reads: every exit of a block (its end, `return`, `break`, `continue`, a failing
  `try`, panic, cancellation, a resource limit and termination) releases the owners still live
  there in one sequence, the same owners in the same newest-first order as the block's normal
  end, resources and copyable bindings interleaved as they were declared. As accepted, the VM's
  memory pass rebuilt every unwind plan from a state that tracked only linear owners, so panic,
  cancellation and `exit` released every channel-holding or function-typed binding after every
  resource, oldest first. The pass now tracks the copyable owners the checker holds beside the
  linear ones, in one acquisition order, and the WIR-M verifier checks for every body that each
  plan is that order cut down to the owners live at its exit and that each exit names every held
  binding bound there. An evaluated temporary that may reach a channel, an argument, a receiver,
  a literal's element or a scrutinee whose expression has not finished, is an owner of those
  plans from its write to its last use, newest of all, as `[R-UNWIND]` says of produced operands;
  the verifier checks that each plan lists its bindings and temporaries newest first.
- The Decision's "A tested binding whose value reaches a channel at its last use leaves a copy in
  a shadow register" and the Amends entry for ADR-0145 ("for one that may, the engine decides at
  run time") read: a tested binding is never moved or borrowed, so its value leaves its register
  only by the release at its last use, and that release keeps the value in a shadow register when,
  at run time, it reaches a channel. A by-value parameter and a binding a closure shares are never
  released early, so their own register holds them. A copyable part a `_` matches is stored
  nowhere. As accepted, `let (n, _) = t` stored the `_` part into a slot of its own whose shadow no
  plan named, so that copy lived to the end of `main`, and a loop's iterable was no owner at all,
  so an unconditional `break` closed a channel in it before the body ran.
- The Interactions' "one byte per heap object (a header field)" reads: two bits of each heap
  object's count word. Its costs read as `docs/design/memory.md` states them: where no channel is
  live, a tested binding's last use is a copy and a release instead of a move, each release of
  one and each store into one tests one flag of its body, a block end whose only owners are
  shadows is one instruction, and a by-value parameter that may reach a channel is never moved;
  while one is live, the release asks the cached answer and walks the value the first time, and a
  release that leaves more than the 1024 values drained inline walks the rest once, outside the
  per-turn budget of ADR-0140, to find the values that reach a channel. The Rationale's "it costs
  one instruction at each block end that holds a tested binding" is that list.
- "Revisit if" gains what was measured. On the implementation as accepted, user CPU time on a
  loaded machine over two runs rose about 10 percent on the interface-heavy VM benchmark, from one
  extra instruction per iteration of a generic loop body, and 1 to 6 percent on the others; the
  memory counters were identical. That is above the "few percent" this section names on one
  benchmark, and the law stays: the cost is removed by the VM's speed work, with fewer
  instructions per loop iteration and releases folded into last uses. The copy and release that replace a tested binding's move, and the held parameters,
  are not measured yet: no timing was possible where this note was made.
- The Acceptance gains `crates/wizc/tests/programs/laws/a_lent_parameter_holds_nothing.wzi`,
  `every_exit_releases_one_sequence.wzi`, `a_loop_holds_its_iterable_until_it_ends.wzi`,
  `a_pattern_copies_a_binding_and_consumes_a_temporary.wzi` and
  `an_evaluated_temporary_is_the_newest_owner_on_unwind.wzi` beside it, run the same way.

**Amended 2026-12-19 by this note.** [ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md)
replaced the native tier this record's Interactions describe: native code now runs channel
programs itself and never returns to the VM. Its lowering released a tested binding at its last
use and never filled the shadow, so a function value that held a channel closed the buffered
resources early in five of this record's acceptance programs. One change.

- The Interactions' sentences from "a body with a channel-typed binding is not compiled natively"
  through "the native early release is unobservable" read: native code keeps the same shadows the
  image names. It decides "may reach a channel" from the type alone, which is concrete in the
  instance it compiles: a tested binding whose type has a channel, a function value or a type
  parameter as a part moves into its shadow at its last use and is released by the block's
  cleanup, on every exit, and a store into the binding releases what the shadow kept. Any other
  tested binding keeps the last-use release. A program with no channel type compiles as before.
  Holding a value that turns out to reach no channel is the lexical rule itself, so no program
  observes the difference from the VM's run-time test.

**Amended 2026-12-22 by this note.** In a function over `<resource T>` called with a channel, this
record could be read two ways, and the implementations had split on it. Stage 0's `run` moved the
value, so the channel closed where its last taker ended. The Wizzy compiler, on both engines, and the
Core oracle copied it, so the first binding held the channel to its block's end. Stage 0's `build`
refused such bodies as malformed. On
`crates/wizc/tests/programs/laws/a_resource_type_parameter_moves_at_every_instance.wzi` and on a
program for each way of handing a value on, the oracle disagreed with stage 0's `run` before this
note. Four changes.

- The Decision's "for every value: passing or reading a named binding copies its value, so the
  binding still holds it" reads: for every value whose type, as the function writes it, is `Copy`.
  A value whose written type is a `resource` type parameter, or holds one, moves when it is passed,
  returned, bound or taken out by a pattern, whatever the type argument is. Its binding then holds
  nothing. A value never passed on is still released at its block's end.
- The reasons. `check` already refuses a second use of such a value, so the body must not behave as
  if a copy stayed behind. The same body then closes a resource and a channel holding that resource
  at the same points. This record's sentence speaks of values that can be copied, which
  `resource T` does not promise.
- Passing such a value to a parameter whose written type is a copyable one, as a call through a bound
  does when the implementation names its own type, makes that parameter its one owner. The parameter
  is an ordinary by-value one, so it holds the value until its function returns, and the channel
  closes there.
- What changes. A function over a plain `<T>` is unchanged, and so is every type without a type
  parameter. The language's own functions over `<resource T>` follow the rule too: `map` on a list,
  a range, a stride and an `Option`; `remove`, `truncate` and `extend` on a list; `insert`, `remove`
  and iteration of an `Arena`; `add_node`, `connect`, `disconnect` and `remove_node` of a `Graph`.
  None of them was seen to close a channel at a different point: programs that call each of them
  with a channel, a function value and a struct holding a channel printed the same with the old rule
  and the new one (`tested`), because no code that prints runs between the two points inside them.
- How the compilers decide. One question on the written type gives a value's ownership class, and
  only a value of the copied class is ever held, so none is both moved and held. The Acceptance
  gains the program named above.
