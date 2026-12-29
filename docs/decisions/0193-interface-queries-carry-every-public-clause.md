# ADR-0193: Interface queries carry every public clause

- Status: accepted
- Date: 2026-11-09
- Extends: [ADR-0034](0034-effect-versioning.md), [ADR-0040](0040-fip-compatibility.md)
- Amended by: the owner's 2026-11-10 decisions (see the amendment note below),
  [ADR-0250](0250-effect-aware-install-locks-narrow-the-prior-art-claim.md) (later effect-lock prior art)

## Problem

[ADR-0034](0034-effect-versioning.md) decided four queries (`public_interface`, `interface_diff`,
`diff_certificate`, `def_hash`) and a publish-time refusal, and said "The registry is now specified enough to
build: it needs `public_interface`, `interface_diff`, and a publish-time check." [ADR-0040](0040-fip-compatibility.md)
widened the compatibility rule from effects to every clause a `pub` signature carries and said `interface_diff`
and `diff_certificate` "widen from effects to clauses; the queries change shape before either is built".
Neither was built. Two shapes now disagree.

- ADR-0034 gives the diff verdict `additive | breaking | effect-breaking`, and ADR-0040 replaces
  `effect-breaking` with `clause-breaking`.
- The code has a third: `PublicCompatibility` in
  [crates/wizc/src/api/authority_transition.rs](../../crates/wizc/src/api/authority_transition.rs) is
  `Compatible | EffectBreaking | Unassessed | NotApplicable`, which `wzi authority-transition` already
  prints. A tool that consumed both would see two vocabularies for one judgment.

ADR-0040 also says `fip` is "inferred, displayed and assertable", and spec/01 lists `fip` among the claimed
words, but no record gives it a display row, so the one clause the rule names that nothing computes is `fip`.
G-073's registry makes the publish-time refusal real, which is why this is decided now.

## Program

The registry's refusal on a mislabelled bump, as a transcript in the shape this record admits. A package at
`1.2.3` whose `pub fn load` gains `net` is published as `1.2.4`:

```text
$ wzi publish --registry ../registry
error[mislabelled-version]: 1.2.4 over 1.2.3 widens a public clause
  pub fn load: uses fs.read -> uses fs.read, net     clause-breaking{effect}
  required: a new major version (2.0.0)
  certificate: this diff cannot perform effects outside {fs.read, net}, and one public signature changed
```

`wzi authority-transition` already compares one function before and after an edit, and the same verdict
type serves it after this record
([`crates/wizc/tests/authority_transition.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/authority_transition.rs)).

## Decision

**One verdict type and four queries carry every public clause, through the query catalogue, so `serve`, MCP and
`--json` share them.** The verdict is `additive | compatible | clause-breaking{effect|fip} | breaking`, and
`PublicCompatibility` in `wzi authority-transition` is reworked onto it. `public_interface(root)` returns each
`pub` item with its signature (reusing the rendering of `wzi doc --json`), its declared `uses` ceiling, its
flow labels and refinement clauses, its conformances and its inferred `fip` clause. `interface_diff(a, b)` returns the
verdict and, per changed item, which clause moved and in which direction: a widened ceiling, a removed
conformance, a weakened flow label or refinement are `clause-breaking` or `breaking` per the table of
ADR-0040; a changed signature shape follows ordinary semver as `breaking`; a new `pub` item is `additive`; a
narrowing is `compatible`. `diff_certificate(base, patch)` is a bound, never a proof, rendered as
ADR-0034's sentence: *this diff cannot perform effects outside {...}, and no public signature changed* (or
how many did). `def_hash` is the sha256 of the canonical formatted declaration, tagged `scheme = "fmt-1"`, so a
change of canonical form is a new scheme and never a silent change of hash. **`fip` is an inferred,
displayed per-function clause computed in checking before any backend is chosen**
([ADR-0040](0040-fip-compatibility.md) part 1); the assertion spelling stays reserved, so no `pub` item can
promise `fip` in M2, an inferred change is shown in `interface_diff` and `wzi effects` as a displayed delta, and by
ADR-0040 part 3 it never sets the verdict. The `fip` case of `clause-breaking` is the slot for the day an
assertion is decided. **`wzi publish` runs `interface_diff` against the registry's previous release of the
name and refuses a version bump smaller than the verdict requires**: `breaking` and `clause-breaking` need a
new major, `additive` a minor, `compatible` a patch or more.

## Rejected

- **Keeping `PublicCompatibility` beside the new verdict.** Two vocabularies for one decision guarantee that a
  CI step and a registry disagree. The enum has one producer, and it moves.
- **Computing the diff from source text.** A formatting change or a reordered import would read as an
  interface change, and a rename would not read as one. The queries run over the checked program, as ADR-0034
  said.
- **Hashing by elaborated form.** A `def_hash` that changes when the compiler improves its elaboration makes
  every toolchain release a cache flush. The canonical formatted declaration is stable by the formatter's
  own idempotence law, and the `scheme` tag is how a change is announced.
- **Asserting `fip` in M2.** An assertion makes a promise to callers and a toolchain regression into a version
  event (ADR-0040 part 3). The inferred display is the cheapest honest step; no program asks for the assertion.

## Interactions

- Memory: `fip` reports whether a function allocates, from the compiler's memory analysis, and adds no
  representation; the counter laws of [docs/design/memory.md](../design/memory.md) stand.
- Effects: the ceiling is the declared `uses` clause and the headroom rule of ADR-0034 part 2 stands:
  `dead-effect` is a warning on `pub` items. The inferred clause stays separate
  ([ADR-0080](0080-uses-projects-nominal-captures.md)).
- Authority: `ambient` declared by a dependency is a widened ceiling and therefore `clause-breaking{effect}`
  ([ADR-0194](0194-ambient-is-checked-where-a-package-boundary-is.md)); the publish-time refusal is the
  registry half of ADR-0034's rule. The verdict feeds the lock's declared facts
  ([ADR-0190](0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md)).
- Concurrency: none.
- Tooling: the four queries are catalogue entries served by `serve`, MCP and `--json`;
  `wzi authority-transition` prints the new verdict; `wzi effects` shows `fip` beside the clause it infers.
  `def_hash` is for caching and agent memoization and is not the storage model (ADR-0034 part 4).
- Native and component boundaries: a generated binding's public surface is a `pub` signature like any other,
  so it appears in `public_interface` with its declared clauses.
- Self-hosting: none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md); nothing migrates
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). The `camelCase` verdict names in
`wzi authority-transition --json` change with the enum, which no pinned project reads. At the Foundation
Baseline the verdict vocabulary is part of what the registry's refusal means and changes only under the
migration law.

## Acceptance

`crates/wizc/tests/interface_diff.rs` (retired on 2026-11-14; no tag holds it): each clause of the ADR-0040 table moves in each direction and yields the
named verdict; `diff_certificate` renders ADR-0034's sentence; `def_hash` is stable under reformatting and
carries `scheme = "fmt-1"`; an inferred `fip` change is displayed and leaves the verdict alone; a differential
test shows `wzi authority-transition` and `interface_diff` agree on the same edit. `crates/wzi/tests/packages.rs`
pins the publish-time refusal and the accepted bump (an abnormal case: a failed publish leaves the registry
unchanged).

## Rationale

ADR-0034's rule was written to be fixed "before a registry exists to ossify it", and G-073 is that registry, so
the queries it consumes are built with it. The Elm package manager enforces semantic versions by diffing
interfaces at publish, and the research record behind ADR-0034 found no tool that includes effects (`cited`);
including every clause is the generalization ADR-0040 argued. Displaying `fip` without asserting it keeps the
clause computed once, in checking, with no backend, so it can join the compatibility rule the day an
assertion is decided, without the analysis having to move.

## Revisit if

A library asks to assert `fip` and the inferred display proves too fragile to promise (ADR-0040's trigger), or
`fmt-1` changes in a way that would make `def_hash` caches churn across a toolchain release. Either would be a
record naming the new scheme or the removed assertion form.

**Amended 2026-11-10.** `versionCheck` is the fifth catalogue query: `wzi publish` calls it, and it
answers the diff or `error[mislabelled-version]`.

**Amended 2026-12-28 by [ADR-0250](0250-effect-aware-install-locks-narrow-the-prior-art-claim.md).**
The Rationale's "no tool that includes effects" repeats the earlier search too broadly.
Flix's 2026 effect-aware package manager compares effect lock files on upgrade. The
publish-time public-clause version check decided here is a different operation.
