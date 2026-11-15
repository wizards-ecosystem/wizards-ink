# ADR-0165: List.any stops at the first match

- Status: accepted
- Date: 2026-10-23
- Extends: [ADR-0094](0094-the-evidence-gated-collection-surface-lands.md), the
  evidence-gated collection surface

## Problem

Four recorded algorithm programs need to ask whether a list contains a value satisfying
a predicate. LC73 needs it in the solver; LC210, LC211 and LC212 need it in their tests.
[WZA-015](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/findings/WZA-015-remaining-library-gaps.md) records the
double negation, full counting pass and chained comparisons used instead. The owner
approved the ordinary `List.any` function and the contract below on 2026-10-23.

## Program

The [predicate fixture](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/list_any/any_visits_in_order_stops_at_the_first_match_and_preserves_snapshots-01.wzi)
checks first, middle, last and absent matches, and retains a snapshot while the callback
mutates the caller's list. The approved spelling is:

```wzi
let contains_zero = [3, 0, 7].any(fn(value) { value == 0 })
```

The [recorded algorithm findings](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/findings/WZA-015-remaining-library-gaps.md)
supply the demand; the fixture specifies this addition's behavior.

## Decision

Add `pub fn any<T: Copy>(xs: List<T>, holds: fn(T) -> Bool) -> Bool` to the prelude as
ordinary Wizzy source. It visits elements from left to right, returns `true` immediately
after the first predicate result of `true`, and calls no later predicate. It returns
`false` for an empty list or when every predicate result is `false`. The list is passed
by value under existing value semantics. Callback effects, suspension, panic,
cancellation and execution limits follow ordinary calls. Both `xs.any(holds)` and
`any(xs, holds)` use the existing name-resolution and shadowing rules.

## Rejected

- **Keep only `!xs.all(fn(value) { !holds(value) })`.** This already short-circuits.
  Naming the positive query removes the negation pair in uses that need it, with no
  new compiler mechanism.
- **Use `xs.count(holds) > 0`.** It evaluates later callbacks after a match, changing
  effects, failures and work. It does not implement this contract.
- **Add an intrinsic or new syntax.** A loop and early return implement the contract;
  neither requires a new runtime path or grammar rule.

## Interactions

- **Memory:** `Copy` excludes resource elements. Existing value snapshots survive callback
  mutation. The predicate visits at most the prefix through the first match; that bound
  excludes callback work and eventual backing-storage retirement.
- **Effects and authority:** inferred callback authority reaches the caller even when the
  list happens to be empty. The helper supplies no authority of its own.
- **Concurrency:** a callback can suspend and resume. Cancellation and cleanup use the
  ordinary call and task boundaries.
- **Tooling:** the generated prelude inventory, completion candidates and inferred summaries
  include the function through their existing source-based paths.
- **Native and component boundaries:** ordinary supported native calls and fallback apply;
  this adds no portable representation or foreign-call guarantee.
- **Self-hosting:** the helper is ordinary Wizzy source with no new bootstrap primitive.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md), owned by G-056.
No existing spelling is removed. Local definitions retain their existing precedence.
Other WZA-015 library and syntax requests remain separate decisions.

## Acceptance

`list_any.rs` checks exact visitation, no callback for
an empty list, early stopping before a later panic, caller snapshots, direct and UFCS
shadowing, callback effects, the `Copy` refusal, suspension, panic and cancellation
cleanup, and typed call-depth refusal. Tree and VM observations must agree on their shared
sequential surface; native-enabled execution must agree, with supported scalar callback
bodies and actual native entries observed. Suspension and cancellation require VM/native
agreement and the tree walker's explicit concurrency refusal, as specified by the
[existing backend boundary](../design/compiler-architecture.md).
The generated inventory and existing compiler work, allocation, cancellation
and fit controls must remain valid. G-056's algorithm comparison and owner declaration
requirements remain unchanged.

## Rationale

This adds one named query demonstrated by actual programs. It uses the same list and
callback model as `all`; the implementation introduces no compiler or runtime branch.
The feature-subtraction tradeoff is one exported helper and its documentation in exchange
for repeated negation and erroneous full scans. Soundness, tooling and concurrency use
existing mechanisms; there is no migration burden or added runtime trusted base.

## Revisit if

Recorded programs require searching a collection of resources without consuming it, or
an iterator search contract differs from this list query. Such evidence needs a separate
owner decision; it does not silently relax `Copy` or change callback order.
