# ADR-0211: A function type with no `uses` holds no capability

- Status: accepted
- Date: 2026-11-16
- Amends: [ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md) (what crossing a
  task boundary takes)

## Problem

ADR-0184 decides that crossing a task boundary takes one visible call: `spawn f(delegate(dir))`
runs and `spawn f(dir)` is refused naming `Delegated`. The checker enforces that for every value a
`spawn` or `supervise` body captures, except a function value whose type has a row written empty.
`[S-SPAWN]` admits that one because such a function cannot exercise authority. It can still hold
authority. A closure stored in a field typed `fn() -> Delegated<Caps>` may capture `caps`, and the
task that receives the field calls it and unwraps a root nobody delegated to it. The same closure
fits an `Option` payload, a list element, a generic `Box<T>`, a function's result, or a closure of a
generic function that captures a value of its type parameter. Every one of those programs checked
clean and ran (audit `arguments`, finding 2, confirmed 2026-11-16 with twelve variants).

The audit of the crossing rule (`core`, finding 4, and its confirmer's N1 and N2) found the checker
wrong in two more ways. It looked up the closures it exempts by a slot number without the body the
slot belongs to, so a closure holding an `io.Console` crossed whenever an unrelated closure
elsewhere in the function had a free closure in the same slot. And it judged every captured name
inside a spawned body, including a task's own locals read in a closure the task writes, so it
refused `spawn { let mine = receive(d); run(fn() { greet(mine) }) }`, which Core admits.

## Program

[`capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi`](../../crates/wizc/tests/programs/capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi)
was the run program that showed the hole. It is now refused where the closure takes the field's
type:

```wzi no-parse
struct Job {
    work: fn() -> Int
}

fn main(caps: Caps) uses io {
    let out: Channel<Delegated<io.Console>> = channel(1)
    let job = Job(work: fn() -> Int { pass_on(caps, out) }) // refused: the closure holds `caps`
    ...
}
```

[`capabilities/a_function_type_with_no_uses_holds_no_capability.wzi`](../../crates/wizc/tests/programs/capabilities/a_function_type_with_no_uses_holds_no_capability.wzi)
refuses the variants: a field, a named closure stored later, an `Option` payload and a list element
passed where the type is written, a generic `Box` whose row a later typed use settles, a returned
closure, and a generic closure that captures an unbounded type parameter.
[`capabilities/a_function_whose_row_is_unsettled_does_not_cross.wzi`](../../crates/wizc/tests/programs/capabilities/a_function_whose_row_is_unsettled_does_not_cross.wzi)
refuses the same closures at the `spawn` when nothing settles their row.
[`capabilities/a_function_type_with_no_uses_takes_its_capability_as_a_parameter.wzi`](../../crates/wizc/tests/programs/capabilities/a_function_type_with_no_uses_takes_its_capability_as_a_parameter.wzi)
runs the neighbours the rule keeps: the capability passed in as a parameter, a closure that says
`uses io`, a closure that holds only a free closure, and a console delegated before the task starts
and handed over as the `Delegated` value. The same refusal program refuses a stored closure whose
body writes `delegate(caps)`: the call would run later, in whichever task calls the closure, so
`caps` sits bare in its environment.
[`capabilities/a_task_closes_over_its_own_locals_in_nested_closures.wzi`](../../crates/wizc/tests/programs/capabilities/a_task_closes_over_its_own_locals_in_nested_closures.wzi)
runs the shapes the checker used to refuse, and
[`capabilities/a_nested_closure_carries_no_capability_into_a_task.wzi`](../../crates/wizc/tests/programs/capabilities/a_nested_closure_carries_no_capability_into_a_task.wzi)
refuses the slot-collision leak and a parent's capability or function value carried in a nested
closure.

## Decision

**A closure takes a function type whose row is written empty only when none of its own captures
meets a crossing clause of `[S-SPAWN]`: a capability nominal outside `Delegated<C>`, whatever the
closure does with it, a value whose type holds a type parameter without a `Transfer` bound, or a
function value that could not itself cross.** The capability clause's exemption for a `delegate`
argument does not apply here: a stored closure's body runs later, in whichever task calls it, so
the call would delegate in that task a capability that reached it bare. It applies only where the
parent's own task evaluates the call. The check runs where the value meets the type: a
field, an argument whose parameter type nests the function type, a result, a collection element or
payload, and a type argument whose row the program settles empty. It follows the value through
bindings, branches and row variables, so a named closure stored later is judged where it is stored.
The refusal is `capability-crossing` at that point; it names the captured value and says to delegate
it first and hand over the value (`let handed = delegate(caps)`), to pass it in as a parameter, or to
give the type a `uses` clause. "Written empty" is one predicate at both
sites: the row, once settled, is `uses` with no effect. A row the program leaves unsettled, which
includes a local `let` annotation's (its row is inferred), counts as not empty at a `spawn` and is
not judged where it is stored, so such a closure is refused where it would cross. By induction a
function value of a type written without `uses` holds no capability, so `[S-SPAWN]`'s admission of
such a value is ADR-0184's rule and not an exception to it: a capability reaches another task only
inside `Delegated<C>`, as a value. The crossing clauses judge a name only when its
capture chain, followed outward through the closures between, reaches one of the judged closure's
own captures; a task's own locals, read in closures it writes, are not judged, and a parent's
capability read in such a closure still is. The free closures `[S-SPAWN]` exempts are found by the
binding a capture names, its body and slot together.

## Rejected

- **A closure's row includes the authority of every capability it captures.** A function value
  with an empty row could then hold no capability either, with no store-site check. It reverses
  three accepted records: [ADR-0080](0080-uses-projects-nominal-captures.md) says `uses` lists what
  a call may exercise and keeps possession and behaviour apart, G-047's held row makes a bare stored
  `fn` authority-free unless a row is written or inferred, and Core's `retained` origin is not in
  `A`. It turns `wzi capabilities` and the launch check into reports of possession, which refuses
  accepted programs: `evals/package-interop`'s stored `read_rows(sink)` gains `fs.write` and the
  network, and the revocation fixture's `fn() { probe(view) }` gains `fs.write` in `main`. It still
  misses a generic closure that captures a `T` later instantiated with `Caps`, because no row can
  name a type parameter's authority, and it needs a type-level authority set for capabilities,
  although ADR-0184 puts their rights in the value.
- **Keep the `delegate` exemption at the store site, so such a function type holds no capability
  it can hand over bare.** It admits `Job(work: fn() -> Delegated<Caps> { delegate(caps) })`. The
  closure can give out only a `Delegated`, but the law then needs a qualifier, and a bare capability
  sits in the closure's environment inside another task, which delegates it there at a time the
  parent no longer controls, one revocation-sensitive step after the parent's own.
- **Look inside `Delegated<_>` in a spawned function type's signature.** It refuses the fields that
  return a `Delegated<Caps>`, and misses every variant that returns an `Int` and sends the
  capability on a channel the task already holds.
- **Weaken the law instead.** README, spec/09, spec/11 and ADR-0184 would say a task exercises a
  capability only after unwrapping a `Delegated` it may build itself from a capability in an
  authority-free function value. That keeps every program and gives up the visible handover
  ADR-0184 chose, which is the hazard its third Rejected item names.

## Interactions

- **Memory:** none.
- **Effects:** rows stay exercise sets. A function value's summary carries one more fact, the first
  capture a crossing clause refuses, which flows with the value through bindings and row variables;
  a call never passes it on, and the enclosing function's summary never holds it.
- **Authority:** `Delegated<C>` is the only way a capability reaches another task, at the value
  level as well as at the authority steps.
- **Concurrency:** a task's own locals read in nested closures are admitted, as Core already said.
- **Tooling:** one more `capability-crossing` site, with its own message and `wzi explain` text.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The rule refuses programs
that checked before; the one corpus program that showed the hole is now `check-fail`. The
over-refusals it removes widen what checks. There is no epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

The programs above in the corpus, on both engines, with the old hole program refused;
`capability_threats`, `supervise` and `package_interop` stay green.

## Rationale

The store-site rule enforces the record already accepted instead of changing what rows mean. It
refuses only closures that hold what their type says they cannot, and the corpus search found every
such program to be one written to show the hole. Judging each closure by the same clauses at both
sites keeps one rule to learn, and the `spawn` site needs no provenance for a function whose type
has no `uses`.

## Revisit if

A real program needs an authority-free callback that holds a capability it never exercises and is
never sent to another task, which would move the rule from the store to the crossing; or the row of
a stored function becomes a possession set for another reason.
