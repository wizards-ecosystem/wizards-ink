# ADR-0169: An `inout` function parameter has a fixed row

- Status: accepted
- Date: 2026-10-25
- Amends: [ADR-0018](0018-research-pass-refinements.md) ("Effects": a bare `fn(A) -> B`
  in a parameter position is implicitly effect-polymorphic); [spec 05](../spec/05-functions.md),
  [spec 13](../spec/13-effects.md) and [Core](../formal/core.md) in which positions are
  forwarded and in the row of a constant

## Problem

ADR-0018 makes a bare function type in a parameter position effect-polymorphic: the
parameter forwards whatever its argument does, so the caller is charged for the argument
and the callee for nothing. That reading is sound for a by-value or `read` parameter,
because the callee can only call the value or pass it on. An `inout` parameter is
different: the callee can also write a new function into the caller's place, and that
function outlives the call.

With a forwarding `inout fn(String)`, `fn set(slot: inout fn(String)) { slot = shout }`
type-checks with no clause even though `shout` uses `io`, because a forwarded row accepts
any function. The caller's `var f = quiet` then holds `shout` after `set(&f)`, and
`f("...")` prints from a function whose signature names no authority. The forwarded row
describes what the argument does on the way in; nothing describes what the callee leaves
behind.

## Program

[`an_inout_function_slot_keeps_its_row-02.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-02.wzi)
writes `shout` into a bare `inout fn(String)` slot, by `&` on a local and on a struct field,
and calls the result where no clause names `io`; the write of `shout` into the slot is
refused with `escaping-effectful-fn`.
[`-01`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-01.wzi)
writes and calls through the slot in one body.
[`-03`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-03.wzi)
declares the slot `inout fn(String) uses io`, lends it by `&` and as a receiver, and prints
the same lines on the tree walker, the VM and the native tier.

[`a_constant_or_default_holds_its_values_to_their_rows-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-01.wzi)
stores `shout` in bare function positions of a constant and of a default argument,
directly and through a struct, and each of the four writes is refused with
`escaping-effectful-fn`; [`-02`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-02.wzi) reaches the same refusal through another
module's constant. [`-03`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/effects/a_constant_or_default_holds_its_values_to_their_rows-03.wzi) writes the row on the field and prints through
the constant and the default on the tree walker, the VM and the native tier.

## Decision

A bare function type at the top of an `inout` parameter's type means the empty row, like a
struct field or a result: the parameter is a place its caller keeps, not a forwarded
position. The caller's place and the parameter share that one fixed row. A function the
callee writes into the slot is held to it (`escaping-effectful-fn` when it does not fit), a
call through the slot exercises the row, and a local lent to the slot by `&` or as a
receiver may afterwards hold any function the row admits. A slot that must hold an
effectful function writes its row, `inout fn(String) uses io`. By-value and `read`
parameters keep ADR-0018's forwarding unchanged. A constant is stored data as well: its
type is settled before any body reads it; written with an annotation the constant has that
type, and written without one each row in its type is the join of the rows of the function
values its initializer holds. A constant's initializer and a default argument hold each
function value to the row of the position it flows into, so an effectful function stored
in a bare position of either is `escaping-effectful-fn`, and a call through a constant or a
default exercises the row it carries.

## Rejected

- **Keep forwarding for `inout`.** It lets a callee store authority in its caller's place
  with no clause on either side, which is the leak the program above shows.
- **Forward on the way in and infer a row for what is written back.** The written-back row
  would be a second, hidden signature component that a caller depends on and an API change
  can silently widen; a written row on the parameter states the same thing in the signature.
- **Refuse bare function types in `inout` parameters.** It forces a row onto every slot,
  including the authority-free ones, where the empty row is the right answer and is what a
  bare field already means.

## Interactions

- Effects: a call through an `inout` slot is charged at its row like any stored function
  value; the slot no longer appears among the function's forwarded parameters.
- Authority: `--deny-all` and the launch check see the authority a written slot carries,
  because it is now in a clause.
- Memory, concurrency: none; `inout` keeps its ownership-threading meaning.
- Tooling: the effects query lists no forwarded parameter for an `inout` slot.
- Native and component boundaries, self-hosting: none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). A program that
wrote an effectful function into a bare `inout` slot is now refused with
`escaping-effectful-fn` and is fixed by writing the row on the parameter. A constant or
default argument that stored an effectful function in a bare position is refused the same
way and is fixed by writing the row on that position.

## Acceptance

`an_inout_function_slot_keeps_its_row`, `a_constant_or_default_holds_its_values_to_their_rows`,
`a_constant_callable_exercises_its_row` and
`a_constant_callable_runs_in_cleanup_conversion_and_tasks` in [`crates/wizc/tests/effects.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/effects.rs),
with the programs above.

## Rationale

The row of a function type answers what a call through a value of that type may do. A
forwarded row can answer that only for a value that arrives from the caller and leaves
with the call. An `inout` slot is stored data the caller keeps, so it needs the answer
stored data has, which ADR-0018 already gives fields and results. Treating it the same way
adds no mechanism: it removes one exception from the forwarding rule.

## Revisit if

Programs need an `inout` function slot whose written-back authority varies with each
caller, with evidence that a written row on the parameter cannot express it.
