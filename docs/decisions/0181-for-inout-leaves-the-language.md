# ADR-0181: `for inout` Leaves the Language

- Status: accepted
- Date: 2026-11-02
- Supersedes: [ADR-0106](0106-mutating-iteration-is-an-exclusive-element-projection.md)
- Amends: [ADR-0018](0018-research-pass-refinements.md) (its `for inout x in &xs` clause)
- Extended by: [ADR-0206](0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) (the place question this record left to G-096's design is answered: no call yields a place)

## Problem

`for inout x in &xs` is a second way to do what an index loop does. In the corpus (`examples/`,
`evals/leetcode/problems/`, `generated/selfhost/` and `benchmarks/`), 2 of 1,127 `for` statements
used it: LC48's row reversal and LC1584's relabeling. Both read as plainly with an index.

The form was not cheap for those two uses. It had its own path through every layer: a field on the
loop's syntax tree, an element-hole frame in the tree walker, a commit on every exit in the VM
compiler, a loop-wide exclusivity check, a binder rule in the linearity checker, a storage rule in
the escape analysis, three formal rules, two diagnostics, and about 30 fixtures testing how those
parts combine.

## Program

[LC48](../../evals/leetcode/problems/lc0048_rotate_image.wzi)'s `reverse_rows` and
[LC1584](../../evals/leetcode/problems/lc1584_min_cost_to_connect_all_points.wzi)'s relabeling
loop, both now index loops.

## Decision

**`for inout` is not part of Wizzy.** `for inout x in &xs` is a parse error with its own code,
`no-for-inout`, whose message and `wzi explain` entry show the index loop:

```wzi
fn double_all(xs: inout List<Int>) {
    for i in 0..xs.len() {
        xs[i] *= 2
    }
}
```

`inout` parameters and `&` at the call are unchanged, including an element place such as
`grow(&xs[i])`, its take and writeback, and its cleanup on panic and cancellation. That is the one
mechanism left for lending a place out, and the laws the loop used to exercise are now tested
through it. The loop's rule that the body cannot touch its collection goes with the form, since
nothing holds the collection any more: an index loop reads and writes `xs` freely, and each access
is checked where it happens. `for pattern in value` is unchanged and stays the one iteration form.

## What this record does not settle

Speed on such loops was not measured. Numbers are information under
[ADR-0176](0176-performance-numbers-are-information-not-doors.md), so no bound follows either way.

A mechanism that yields a place, whether to a loop or from a call, remains G-096's M3 design
question ([ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md),
[ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md)). It is not answered here, and this
record is not evidence against one. ADR-0131's write through a projection scoped to a call stands:
it needs a call's exclusive projection, which `inout` still provides, not this loop.

## Rejected

- **Keeping the form as sugar for the index loop.** The form's law was not the index loop's: it
  held the collection for the whole body and wrote back on every exit, so it was never plain sugar.
  Sugar with the index loop's law would be a second spelling of one job.
- **Keeping it for its two uses.** Each is a few lines and needs no new helper.

## Interactions

- Memory: an index write goes through the element's place on each access, where the form moved
  each element out once per turn and back at its end. Copy-on-write rules are unchanged.
- Effects and authority: none.
- Concurrency: an `inout` element held across a suspension is still closed on cancellation; the
  fixture that tested this through the loop now tests it through a call.
- Tooling: `wzi fmt`, rename and `wzi explain` lose the form; `inout-for-list` and
  `inout-loop-pattern` leave the diagnostic set, and `no-for-inout` joins it.
- Native: the native tier no longer has a mutating loop to compile.
- Component boundaries and self-hosting: none.

## Migration status

M1, before the Foundation Baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Nothing
has been released, so under [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) there
is no migration epoch. The removed form gets a targeted parse error because its spelling would
otherwise fail with an unexplained message. Every program in the tree moved in this change.

## Acceptance

The parser test `loop_forms_have_one_spelling_each` pins `no-for-inout` for both spellings, the
explain test covers its entry, and the corpus, fixtures and audit-suite pins pass with index loops.

## Rationale

One spelling per job, and the job here is small: an index loop is a few tokens longer and reads the
same. Removing the form now costs nothing to put back later, since `for inout` is refused rather
than given another meaning.

## Revisit if

Real programs show in-place element loops are common and hard to read with an index, or G-096's
design produces one place-yielding mechanism that a loop can use.
