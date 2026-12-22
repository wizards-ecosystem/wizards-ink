# ADR-0136: Six ergonomic changes close the syntax faucet

- Status: accepted
- Amended on 2026-12-22: creating an escaping closure while a call holds its `inout` places reads the whole of each binding the closure captures, so `both(&p.left, fn() { kept = fn() -> Int { p.right.len() } })` is `exclusivity`. The closure copies `p`, and native code held the address of `p.left` across that copy: a later write to `p.right` gave `p` a new object and the call wrote through the old one, which ended in a segmentation fault. An escaping closure written directly as an argument copies before access begins and stays legal. The rule may be relaxed to per-field captures without breaking a program
- Amended on 2026-11-15 by [ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md): the `wzi fix` migration is tested by the corpus runner's fix programs, `fixits/redundant_alias.wzi` among them
- Amended on 2026-10-10 by [ADR-0156](0156-struct-updates-start-with-the-base.md): the reserved struct-update spelling is `Type(..base, field: replacement)`, with constructor layout and the base first. The six forms landed as one M1 package on the tree walker, VM and native tier, with the catalogue claim checks reconciled ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md)); the rehearsal rewrote its one match-or-break loop with `while let`, since it had no queue or channel drains. `for` does not consume an `Iterator` conformer: the consuming form is `while let` over `next()`, and the faucet stays closed.
- Superseded in part on 2026-10-23 by [ADR-0164](0164-a-query-reads-its-receiver.md): the `read` parameter mode, the owner decision with an accepted program that G-055 requires of an exception
- Date: 2026-09-04
- Supersedes: [ADR-0052](0052-imports-name-their-binding.md) decision (mandatory `as`)
- Supersedes: [ADR-0061](0061-loops-and-matching-stand.md) decision 2 (no `if let`, no
  `while let`)
- Amends: [ADR-0003](0003-value-semantics-inout.md), [ADR-0015](0015-object-model.md),
  [ADR-0017](0017-call-syntax-constructors.md), [ADR-0021](0021-calls-and-constants.md),
  [ADR-0050](0050-construction-and-patterns.md), [ADR-0054](0054-boolean-operators.md),
  [ADR-0060](0060-formatter-frozen.md), [ADR-0066](0066-one-symbol-one-job.md),
  [ADR-0108](0108-a-conditional-has-one-layout.md),
  [ADR-0117](0117-one-spelling-per-loop-intent.md),
  [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md),
  [ADR-0119](0119-a-rejected-import-is-a-mark.md)
- Extends: [ADR-0122](0122-the-freeze-covers-what-compiles.md) (one reserved landing site)

## Problem

Owner decision D17 in the [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) lands
"one six-part pre-freeze ergonomics package: two-phase `inout` calls, optional import
aliases, `if let`/`while let`, labeled enum payloads, struct copy-with-changes, and
ordering chains", and G-055 closes the syntax faucet behind it. Each part collides with a
sentence of current law, and the collisions are the record.

**Two-phase `inout` (G-040).** [spec/05](../spec/05-functions.md) states the exclusivity
rule as "Nothing else in the same call may touch a place passed `inout`", and the checker
applies it to argument *evaluation*, so `xs.push(xs.len())` is `error[exclusivity]` while
nothing has exclusive access to `xs` yet. [ADR-0003](0003-value-semantics-inout.md) asks
for "compile-checked exclusivity"; it does not ask for the check to begin before the call.

**Optional import aliases (G-041).** [ADR-0052](0052-imports-name-their-binding.md) rules
"An import states the name it binds. The `as` clause is mandatory." and rests it on the
redundancy being "the same price ADR-0002 already pays for always writing `let`".
[ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) measured that price at
18 of 18 example imports and 72 of 80 fixture imports repeating their last segment, kept
`as` mandatory because "the evidence points at cost, not at harm", and set the revisit
condition: a superseding record "must also say what an optional alias does to
collisions, to ADR-0093's type imports, and to semantic rename". Its counter-evidence is
that "the rehearsal is the current counter-evidence at 20 renames out of 23".

**Conditional pattern binding (G-042).** [ADR-0061](0061-loops-and-matching-stand.md)
decision 2 rules "There is no `if let` and no `while let`. `match` with a `_` arm covers
the need", and [ADR-0117](0117-one-spelling-per-loop-intent.md) repeats "There is no `do
while`, `while let`, loop label, loop value, or value-carrying `break`" while spending
`while` "only for a `Bool` condition". ADR-0061's own reopening condition (lines 103-106)
is "user-written trait implementations arrive", which
[ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) now delivers as explicit
conformance.

**Labeled enum payloads (G-043).** [ADR-0017](0017-call-syntax-constructors.md) rules
"Enum variant payloads remain positional in both construction and patterns";
[ADR-0050](0050-construction-and-patterns.md) repeats "Variant patterns stay positional,
because enum payloads are unnamed"; [spec/03](../spec/03-types.md) says "Variants may
carry positional payloads or none." The cost is already on the record twice:
[ADR-0037](0037-surface-forks.md) section 3 carries a correction note that "the `Other`
payload is positional, because named variant payloads are not Wizzy", and
[ADR-0064](0064-tag-protocol-deferred.md)'s first ground for striking that protocol is that
"It specified an unwritable type."

**Copy-with-changes (G-044).** [ADR-0050](0050-construction-and-patterns.md) answers
functional update with "There is no `..` in construction. Functional update is what value
semantics already gives: `var u2 = u1` then assign." That is two statements and a mutable
binding for one value.

**Ordering chains (G-045).** [spec/04](../spec/04-expressions-and-control-flow.md) line 308
states "Comparison operators do not chain (`a < b < c` is a compile error)", and the parser
refuses the chain as `comparison-chain`
([parser.rs](../../crates/wizc/src/syntax/parser.rs)).
[ADR-0021](0021-calls-and-constants.md) decision 1 keeps comparison structural and
built-in, [ADR-0054](0054-boolean-operators.md) keeps `&&` as the spelled conjunction, and
[ADR-0066](0066-one-symbol-one-job.md) allows a symbol one job; none of the three decided
the chain.

**Layout.** [ADR-0060](0060-formatter-frozen.md) freezes one style with no options and
[ADR-0108](0108-a-conditional-has-one-layout.md) gives a conditional one layout. Each new
form needs its one layout stated, or the freeze covers a form with no canonical rendering.

## Program

- [counting_bits.json](../../generated/problems/counting_bits.json): "A self-referential
  append is rejected by the exclusivity rule." The solution lifts
  `counts[n.bit_and(n - 1)]` into `let fewer` before `counts.push(fewer + 1)`.
- [validate_bst.json](../../generated/problems/validate_bst.json): "Comparisons do not
  chain, so a two-sided range test repeats its middle operand." The solution builds
  `above_low` and `below_high` through `Option.map` where the reference writes
  `low < node.val < high`.
- [sliding_window_maximum.json](../../generated/problems/sliding_window_maximum.json): the
  five-line pop-while loop, `loop { let oldest = candidates.front() ?? break ... let _ =
  candidates.pop_front() }`, twice in one function.
- [generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost): three `import ast as ast` clauses beside
  twenty deliberate renames, measured in the
  [module-ergonomics record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/module-ergonomics-at-scale-2026-09-02.md).
- The channel drain [ADR-0061](0061-loops-and-matching-stand.md) itself records, five lines
  of `loop { match inbox.receive() { Some(msg) => handle(msg) None => break } }`.

Each catalogue record above carries an executable claim check under
[ADR-0098](0098-catalogue-findings-carry-executable-claim-checks.md), enforced by
`problems.rs`. Those checks fail when the named
feature lands, by design: the failing gate is the review prompt for the record.

```wzi no-parse
counts.push(counts[index])                  // two-phase inout
import std.fs                               // binds fs
import compiler.diagnostics as diag         // binds diag
while let Some(oldest) = candidates.front() {
    if oldest > i - width { break }
    let _ = candidates.pop_front()
}
enum AppError {
    NotFound(path: String)
    InvalidConfig(path: String, reason: String)
    Cancelled
}
if 0 <= index < items.len() { }             // index evaluated once
```

## Decision

**Six changes land as one package at M1, and after them the pre-baseline syntax faucet is
closed.** The six, each stated once:

1. **Two-phase `inout` calls.** A call evaluates the callee and every ordinary argument
   left to right, then activates exclusive access for each `inout` place, validates that
   no two exclusive places overlap, and calls. `xs.push(xs.len())` and
   `counts.push(counts[index])` compile. Two overlapping `inout` arguments, escaping an
   exclusive projection ([ADR-0106](0106-mutating-iteration-is-an-exclusive-element-projection.md)),
   and reading a place after its value has been taken stay rejected. A panic or a
   cancellation during argument evaluation happens before any exclusive access begins, so
   no place is written back. This changes evaluation order, not value semantics:
   call-by-value-result and write-back on every return stand as
   [spec/05](../spec/05-functions.md) states them.
2. **Optional import aliases.** `import std.fs` binds `fs`; `import compiler.diagnostics as
   diag` binds `diag`; `as` stays for renames and carries the one meaning
   [ADR-0052](0052-imports-name-their-binding.md) gave it. A type import keeps
   [ADR-0093](0093-an-import-may-name-a-type.md)'s case rule: the binding takes the last
   segment's class whether or not `as` is written. Two imports binding one name, or an
   import binding a name the module declares, are explicit errors, never a silent shadow.
   A rejected import still binds nothing and still answers queries as a mark
   ([ADR-0119](0119-a-rejected-import-is-a-mark.md)); the `missing-import-alias`
   diagnostic and the bare-import migration clause of ADR-0118 and ADR-0119 retire,
   because the form becomes valid.
3. **`if let` and `while let`.** `if let PAT = EXPR { } else { }` and
   `while let PAT = EXPR { }` evaluate the expression once per test, bind only inside the
   successful body, and move under the ordinary pattern rules of
   [ADR-0082](0082-linearity-is-structural.md). `match` remains the exhaustive construct.
   `while let` is [ADR-0117](0117-one-spelling-per-loop-intent.md)'s pre-test intent with a
   refutable pattern in place of a `Bool`, not a fourth intent, and `break`, `continue`,
   cleanup, and cancellation apply to it exactly as to `while`.
4. **Labeled enum payloads.** A variant declares either positional payloads or labeled
   fields. Construction and patterns use the same labels, with
   [ADR-0050](0050-construction-and-patterns.md)'s shorthand and `..`; mixing styles inside
   one variant is forbidden. A labeled variant is a first-class constructor with
   [ADR-0079](0079-one-explicit-type-application.md)'s positional structural type. This
   dissolves [ADR-0037](0037-surface-forks.md) section 3's correction note and
   [ADR-0064](0064-tag-protocol-deferred.md)'s first ground; ADR-0064's decision stands on
   its second ground alone.
5. **Copy-with-changes.** Every struct has one compiler-defined value update: evaluate the
   base once, evaluate the replacements left to right, produce a copy, and reuse the base
   in place only when the reuse is unobservable, which is
   [ADR-0015](0015-object-model.md)'s "pure optimization" clause applied. The mechanism is
   decided here. Its spelling is a reserved landing site under
   [ADR-0122](0122-the-freeze-covers-what-compiles.md), decided by the M1 validation
   against the backend, compiler, and algorithm crucibles, whose stated constraint is that
   `with` already has two claimants: capability attenuation `caps.with(net: ...)`
   ([authority](../design/authority.md),
   [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md)) and the
   capability-mocking statement `with time = FakeClock(start: 0) { }`
   ([ADR-0018](0018-research-pass-refinements.md), [spec/13](../spec/13-effects.md)).
6. **Ordering chains.** `a < b <= c` means `a < b && b <= c` with `b` evaluated once, and
   adjacent comparisons short-circuit left to right. A chain runs in one direction: `<`
   with `<=`, or `>` with `>=`. Mixed directions, `==`, `!=`, and any chain through a
   boolean operator stay ordinary expressions under the existing precedence, and
   `comparison-chain` continues to refuse them. Spec/04 line 308 and the parser's refusal
   of ordering chains are superseded. Comparison stays structural and built-in
   ([ADR-0021](0021-calls-and-constants.md)); a chain gives `<` no second job.

**Each form has one formatter layout.** A chain is one expression on the comparison
precedence level. `if let` takes [ADR-0108](0108-a-conditional-has-one-layout.md)'s chain
group; `while let` takes the `while` layout. A labeled variant declaration and its
construction take the struct layouts. An import without `as` is one line. The copy-with
layout lands with its spelling.

**The faucet closes (G-055).** No further pre-baseline syntax: no `and`/`or`/`not`, block
comments, labeled breaks, loop values, glob imports, general operators, raw-pointer syntax,
annotations, or alternate spellings, unless a Foundation crucible becomes materially worse
without it. Each exception requires a superseding owner decision and an accepted program.

## Rejected

- **One record per change after a freeze**: six separate migrations instead of one. Each
  would carry its own epoch, its own `wzi fix`, and its own reconciliation of the corpus,
  and the six touch the same parser, checker, formatter, and rename code. One package,
  before the baseline, costs one reconciliation and no epoch.
- **A wider package** taking `and`/`or`/`not`, labeled breaks, and glob imports with it.
  [ADR-0054](0054-boolean-operators.md) and [ADR-0052](0052-imports-name-their-binding.md)
  refused those on evidence that has not changed, and no crucible names them. A package is
  bounded by its accepted programs, and every program above is answered by the six.
- **Deciding the copy-with spelling now.** `with` is spent twice already, and the crucible
  that shows which spelling reads best is not written. Fixing the spelling by schedule is
  what [ADR-0122](0122-the-freeze-covers-what-compiles.md) exists to prevent.

## Interactions

- **Memory.** Two-phase evaluation moves when exclusive access begins; the value model,
  copy-on-write, and the exclusive projection rule stand. Copy-with reuse is the existing
  uniqueness optimization and is visible only through `wzi explain-memory`.
- **Effects.** None of the six adds or removes an effect. A `while let` over a channel
  receive carries the same derived facets as the `match` it replaces.
- **Authority.** None, beyond the `with` claimant constraint on the copy-with spelling.
- **Concurrency.** Cancellation during argument evaluation precedes every exclusive access,
  so no write-back is partial. A resource moved by an `if let` or `while let` pattern is
  consumed in the body under [ADR-0082](0082-linearity-is-structural.md).
- **Tooling.** Semantic rename, hover, and completion treat an implicit binding and an
  explicit one identically; `wzi fix` removes a redundant `as last_segment`; the retargeted
  `comparison-chain` teaches the one-direction rule; the ADR-0098 claim checks on the
  catalogue records above fail at landing and are reviewed then.
- **Native and component boundaries.** none
- **Self-hosting.** The rehearsal drops three `import ast as ast` clauses, rewrites its
  queue and channel drains with `while let`, and is the compiler crucible for the copy-with
  validation.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No language
level is declared, so no migration epoch exists
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)): the examples, the
graded catalogue, and the rehearsal are reconciled directly in the landing change, as
ADR-0117 did. No pinned project exists; a project pinned to the Foundation Baseline later
receives all six as part of the baseline. `wzi fix` removes a redundant `as` clause and
touches no deliberate rename.

## Acceptance

research gate: the per-item acceptance lists of G-040 through G-045 in the
[source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md), landed as tests at M1: parser,
checker, Core, tree-walker, VM, native, formatter, and query tests for two-phase calls,
including panic and cancellation during argument evaluation; the rename, hover,
completion, module-file rename, case, collision, and rejected-import cases for aliases;
`Option`, `Result`, enum payload, refutable resource, `break`/`continue`/`return`, cleanup,
and cancellation cases for `if let` and `while let`; constructor value, stored constructor
type, exhaustiveness, shorthand, docs, and rename cases for labeled payloads; generic,
resource, opaque, nested, and copy-on-write cases for copy-with; side-effecting middle
operands, integer and float domains, `Ord` generics, and direction diagnostics for chains;
and one formatter fixture per form. The catalogue gate
`problems.rs` exists today and turns red at landing.

## Rationale

The six are one package because they are one kind of change: each removes a rule that a
reader had to learn in order to write what the reference solution writes directly, and
none adds expressive power. Two-phase calls are Swift's rule for `inout`, where accesses
begin after argument evaluation, and it is the reading `spec/05` already implies when it
says nothing the callee does is visible "while it runs". Optional aliases keep every
guarantee ADR-0052 bought: collisions stay explicit errors, a rejected import still binds
nothing, and every name still traces to one import line, which is the property the record
argued for; the redundancy it accepted as the price is the only thing that goes, and
ADR-0118's own table shows that price paid 90 times out of 98 in application-shaped code.
`if let` and `while let` are the answer ADR-0061 said it would take once trait
implementations arrived, and ADR-0133 has taken that mechanism; the channel drain and the
sliding-window drains are the corpus pressure spec/06 asked for. Labeled payloads make
ADR-0064's unwritable type writable and let error and event payloads be read by name, which
is how [ADR-0017](0017-call-syntax-constructors.md) already argued for struct labels.
Copy-with is the expression form of what value semantics gives, and separating its
mechanism from its spelling is [ADR-0122](0122-the-freeze-covers-what-compiles.md)'s rule
applied to a form no program has compiled with. Ordering chains are Python's rule with one
restriction, a single direction, which is the case every crucible writes and the case a
reader parses without stopping.

Closing the faucet is the other half. [ADR-0126](0126-stability-is-earned-in-stages.md)
makes the Foundation Baseline the freeze point, and a freeze whose surface is still moving
has no credible start. The package is the last pre-baseline syntax change so that the
self-hosting interval measures a fixed language.

## Revisit if

A Foundation crucible reads materially worse without a seventh form, with the accepted
program attached. The record that takes it is an owner decision superseding this one, it
names the crucible line that reads worse, and it lands before the Foundation Baseline is
declared or with the next language level.
