# ADR-0168: A value whose linear parts all moved may be replaced

- Status: accepted
- Date: 2026-10-25
- Amends: [ADR-0082](0082-linearity-is-structural.md) ("Moving aggregates": how a partially
  moved value is reassembled), [Core](../formal/core.md) `[S-BIND]`, and
  [spec 12](../spec/12-resources.md)

## Problem

Core `[S-BIND]` lets an assignment to a linear target restore only "the exact moved place".
After `close(b.l)` on `var b = Box(l: Ledger(..), n: 1)`, the program cannot write
`b = Box(l: Ledger(..), n: 2)`: `b` is an ancestor of the moved place `b.l`, and its field
`n` was never moved. The only way to reuse `b` is `b.l = Ledger(..)` followed by
`b.n = 2`, or a fresh binding. Nothing unsound happens in the refused program: the one
linear leaf is gone, and the part the replacement would discard is plain data.

The rule exists so that replacing an aggregate never silently discards a live linear part.
"Exact moved place" is a sufficient condition for that, not the property itself, and it
refuses every program whose residue is only non-linear data.

## Program

[`a_value_whose_linear_parts_moved_can_be_replaced-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-01.wzi)
closes `b.l` and replaces `b` whole, replaces `o.inner` inside a struct that still owns a
live `keep`, and replaces a struct through a tuple target. It prints the same lines on the
tree walker, the VM and the native tier.
[`-02`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-02.wzi)
panics while building the replacement after the linear part moved: the moved part is not
closed again, and the struct's live `keep` closes once on every backend.
[`-03`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/resources/a_value_whose_linear_parts_moved_can_be_replaced-03.wzi)
keeps the refusal where a live linear sibling remains.

## Decision

An assignment may replace a linear target when every linear leaf of the target's current
value is moved; whatever non-linear data remains is discarded with the old value. The
checker decides "every linear leaf is moved" from the target's type: it descends through
ordinary structs and tuples, and every other linear component (a declared resource, an enum
including `Option` and `Result`, a collection, or a type parameter not known to be `Copy`)
counts as moved only when a move at it or above it is recorded. A target with any live
linear leaf, a borrowed target, and a `read` root remain refused as before
(`resource-overwritten` for a live leaf).

## Rejected

- **Keep "exact moved place".** Sound but stricter than the property it protects; it forces
  field-by-field reassembly or a new binding for no soundness gain.
- **Allow any replacement and close the live linear leaves it overwrites.** This is
  implicit abandonment on the normal path, which ADR-0082 and spec 12 rule out: cleanup on a
  normal path stays written down.
- **Track per-leaf liveness through enums and collections.** Moving out of one payload of an
  enum or one element of a list does not leave a statically known shape, so the checker
  would need flow facts about variants and indices it does not have. The conservative
  "moved at or above" rule refuses those cases instead of guessing.

## Interactions

- Memory: the replaced value's non-linear residue is released like any dead value; the VM,
  the tree walker and the native tier carry the moved paths of a part that moves out whole
  (`carried` in `vm/memory.rs`, `holes_below` in the bytecode validator), so no backend closes
  a moved leaf again.
- Effects, authority, concurrency: none.
- Tooling: `resource-overwritten` keeps its code and now fires only for a live linear leaf.
- Native and component boundaries, self-hosting: none.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The change only
accepts programs that were refused; no accepted program changes meaning.

## Acceptance

`a_value_whose_linear_parts_moved_can_be_replaced` in [`crates/wizc/tests/resources.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/resources.rs), on
all three backends, including its abnormal exit `-02` and its refused `-03` case.

## Rationale

This is the standard substructural reading: a linear value must be used exactly once, and
unrestricted data may be dropped. Rust accepts the same pattern, reassigning a whole struct
after a partial move and dropping the fields that remain. Wizzy differs only where its
resources are linear rather than affine, which is why a live linear leaf still blocks the
replacement. The rule states the property the old wording approximated, so it removes a
restriction without adding a mechanism.

## Revisit if

A program needs to replace a value whose moved part sits inside an enum payload or a
collection element, with evidence that the checker can know that part's shape.
